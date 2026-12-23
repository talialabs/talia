//! Every pane has the same keys for the same things. What gives the keyboard to one says in which
//! pane: without it the leftmost has it, and the next words go to that one's agent or shell.

use std::fs;
use std::path::Path;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::Value;
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::workflows::Scope;
use talia_native::app::{App, Main, PaneId};
use talia_native::workflows_scenes;

use crate::panes::{both, main_mut, path_in, press};
use crate::server::now;
use crate::terminal::{answer, calls};
use crate::wake_keys::sources;
use crate::window::main_of;
use crate::{scene, settle};

/// What takes the first of a key in the whole window.
const WHOLE_WINDOW: [&str; 4] = [
    "tx.focus(",
    ".focus_when_shown(",
    ".return_focus(",
    ".focus_return(",
];

/// What is given back with the pane in its key.
const WITH_PANE: &str = ".focus_return(pane_view::way_back(";

/// The files that may ask the whole window, how often, and why the first there is the right one.
const EXCEPT: &[(&str, usize, &str)] = &[
    ("pane_view.rs", 2, "the helper: a pane that is alone"),
    (
        "composer.rs",
        1,
        "a comment's card is a layer of the window",
    ),
    (
        "quotes_view.rs",
        3,
        "the comment's card is a layer; a new side chat's key is its own",
    ),
    (
        "dictation_view.rs",
        1,
        "the comment's card is a layer of the window",
    ),
    ("surfaces.rs", 1, "a new side chat's key is its own"),
    (
        "live_html_view.rs",
        1,
        "a page's number is its own, and it can be over the window",
    ),
    ("tidy_view.rs", 1, "the pane is in the key"),
    (
        "tabs_view.rs",
        2,
        "one device's tab is renamed at a time: leaving the field ends it",
    ),
    ("row_menu.rs", 1, "the list of threads is there once"),
    ("shortcuts_view.rs", 5, "the settings lie over the window"),
    ("row_layout_view.rs", 1, "the settings lie over the window"),
    (
        "app/notices.rs",
        1,
        "the window's own way back, which has no pane",
    ),
    ("voice_keys_view.rs", 1, "the settings lie over the window"),
    ("voice_words_view.rs", 1, "the settings lie over the window"),
    (
        "browse_view.rs",
        3,
        "the dialogs that find files lie over the window",
    ),
    ("palette_view.rs", 2, "the palette lies over the window"),
    ("plan.rs", 1, "a dialog"),
    ("add_project.rs", 1, "a dialog"),
    ("app/ssh.rs", 2, "a dialog"),
    ("saved_views_view.rs", 2, "a dialog"),
    ("thread_pulls_view.rs", 1, "a dialog"),
    ("draw_view.rs", 2, "a dialog"),
    ("starts_view/create.rs", 1, "a dialog"),
    (
        "project_setup_view/actions.rs",
        2,
        "a page in the place of the panes",
    ),
];

#[test]
fn nothing_in_a_pane_gives_the_keyboard_to_the_first_of_a_key_in_the_window() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        // A call can be on several lines.
        let text: String = text.split_whitespace().collect();
        let asks: usize = WHOLE_WINDOW
            .map(|ask| text.matches(ask).count())
            .iter()
            .sum();
        let asks = asks - text.matches(WITH_PANE).count();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        let may = EXCEPT.iter().find(|(file, ..)| *file == name);
        let may = may.map_or(0, |(_, count, _)| *count);
        // Fewer is no fault: what is taken away needs no change here.
        if asks > may {
            wrong.push(format!("{name}: {asks}, and {may} are known"));
        }
    }
    assert!(
        wrong.is_empty(),
        "use `pane_view::focus`, or say in this list why the first of the window is right: {wrong:#?}"
    );
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn write(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        key(runtime, Key::Text(letter.to_string()));
    }
}

fn secondary(runtime: &mut Runtime<App>, path: &str) {
    let (x, y) = runtime.find(path).expect("its place");
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(runtime);
}

/// What is written in the message fields of the left pane and the right one.
fn written(runtime: &Runtime<App>, panes: (PaneId, PaneId)) -> (String, String) {
    let of = |pane| {
        let pane = main_of(runtime).pane_ref(pane).expect("a pane");
        pane.draft.text.clone()
    };
    (of(panes.0), of(panes.1))
}

#[test]
fn after_a_choice_of_the_at_list_the_rest_is_typed_in_the_same_message() {
    for pressed in [false, true] {
        let mut runtime = scene("beside-streaming");
        let (left, right) = both(&runtime);
        press(&mut runtime, right, "message");
        write(&mut runtime, "@Lamp");
        if pressed {
            press(&mut runtime, right, "suggestion:thread:t4");
        } else {
            key(&mut runtime, Key::Enter);
        }
        write(&mut runtime, "too");
        let (other, own) = written(&runtime, (left, right));
        assert_eq!(other, "");
        assert!(
            own.starts_with("Lamp schedule") && own.ends_with(" too"),
            "{own}"
        );
    }
}

#[test]
fn an_answer_of_ones_own_is_typed_in_the_pane_of_the_question() {
    let mut runtime = scene("beside-question");
    let (left, right) = both(&runtime);
    press(&mut runtime, right, "own");
    write(&mut runtime, "Neither");
    let (other, own) = written(&runtime, (left, right));
    assert_eq!((other.as_str(), own.as_str()), ("", "Neither"));
}

#[test]
fn escape_from_a_menu_gives_the_keyboard_back_to_the_message_of_its_pane() {
    for menu in ["title", "tab"] {
        let mut runtime = scene("beside-streaming");
        let (left, right) = both(&runtime);
        press(&mut runtime, right, "message");
        if menu == "title" {
            main_mut(&mut runtime).open_title_menu("t3", None, now());
            settle(&mut runtime);
        } else {
            let path = path_in(&runtime, right, "tab").expect("the tab");
            secondary(&mut runtime, &path);
        }
        assert!(main_of(&runtime).title_menu().is_some(), "{menu}");
        key(&mut runtime, Key::Down);
        key(&mut runtime, Key::Escape);
        assert!(main_of(&runtime).title_menu().is_none());
        write(&mut runtime, "on");
        let (other, own) = written(&runtime, (left, right));
        assert_eq!((other.as_str(), own.as_str()), ("", "on"), "{menu}");
    }
}

/// A shell below each thread, both with the web app's name for the first of a thread: the pane of
/// the right one. (Those that this app makes have names of their own.)
fn shells(runtime: &mut Runtime<App>) -> PaneId {
    let main = main_mut(runtime);
    for pane in main.panes() {
        main.in_pane(pane, |main| {
            main.open_surface(Surface::Terminal("term-1".to_owned()));
        });
    }
    settle(runtime);
    answer(runtime);
    let main = main_of(runtime);
    let of = |main: &Main| main.held_terminal().is_some() && main.thread_id() == Some("t3");
    let mut panes = main.panes().into_iter();
    let found = panes.find(|pane| main.with_pane(*pane, of) == Some(true));
    found.expect("the shell of t3")
}

/// The thread whose shell the next letter goes to.
fn next_goes_to(runtime: &mut Runtime<App>) -> Value {
    let before = calls(runtime, "terminal.write").len();
    write(runtime, "a");
    let writes = calls(runtime, "terminal.write");
    assert_eq!(writes.len(), before + 1, "one letter");
    writes[before]["threadId"].clone()
}

const SHELL: &str = "screen:term-1";

#[test]
fn a_search_in_a_shell_that_is_put_away_gives_the_keyboard_back_to_that_shell() {
    let mut runtime = scene("beside-streaming");
    let pane = shells(&mut runtime);
    press(&mut runtime, pane, SHELL);
    assert_eq!(next_goes_to(&mut runtime), "t3");
    let mac = cfg!(target_os = "macos");
    let find = KeyEvent {
        key: Key::Command('f'),
        mods: Mods {
            cmd: true,
            logo: mac,
            ctrl: !mac,
            shift: !mac,
            ..Mods::default()
        },
    };
    for button in [false, true] {
        runtime.key(find.clone());
        settle(&mut runtime);
        let before = calls(&runtime, "terminal.write").len();
        write(&mut runtime, "sig");
        assert_eq!(calls(&runtime, "terminal.write").len(), before);
        if button {
            press(&mut runtime, pane, "find-close:term-1");
        } else {
            key(&mut runtime, Key::Escape);
        }
        assert!(path_in(&runtime, pane, "terminal-find:term-1").is_none());
        assert_eq!(next_goes_to(&mut runtime), "t3", "{button}");
    }
}

#[test]
fn a_shells_menu_gives_the_keyboard_back_to_that_shell() {
    for entry in [None, Some("Select all"), Some("Paste")] {
        let mut runtime = scene("beside-streaming");
        let pane = shells(&mut runtime);
        let path = path_in(&runtime, pane, SHELL).expect("the grid");
        secondary(&mut runtime, &path);
        match entry {
            Some(words) => runtime.click(&format!("terminal-menu-{words}")),
            None => key(&mut runtime, Key::Escape),
        }
        settle(&mut runtime);
        assert_eq!(next_goes_to(&mut runtime), "t3", "{entry:?}");
    }
}

/// A page is a tab in a pane, and the thread is still beside it.
#[test]
fn the_reason_of_a_workflows_question_is_typed_on_the_page_beside_a_thread() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    press(&mut runtime, left, "message");
    let main = main_mut(&mut runtime);
    main.focus_pane(right);
    main.set_config(&workflows_scenes::config());
    settle(&mut runtime);
    runtime.click("open-workflows");
    settle(&mut runtime);
    let main = main_mut(&mut runtime);
    assert_eq!((main.pane(), main.page()), (right, Some(Page::Workflows)));
    main.set_workflows(&[workflows_scenes::list()]);
    main.set_workflows_scope(Scope::NeedsYou);
    main.set_workflow_detail(&workflows_scenes::release());
    // Beside a thread the page has room for the list or the question.
    main.show_workflows_detail(true);
    settle(&mut runtime);
    write(&mut runtime, "r");
    assert!(path_in(&runtime, right, "workflow-reason").is_some());
    write(&mut runtime, "fog");
    let main = main_of(&runtime);
    let question = main.picked_workflow_row().and_then(|row| row.ask);
    let question = question.expect("the question that waits");
    let reason = main.reason(&question.key()).map(|edit| edit.text.clone());
    assert_eq!(reason.as_deref(), Some("fog"));
    let of = |main: &Main| main.pane_ref(left).map(|pane| pane.draft.text.clone());
    assert_eq!(of(main).as_deref(), Some(""));
}
