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
use talia_native::issues_scenes;
use talia_native::workflows_scenes;
use talia_native_client::tabs::Direction;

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

/// The files that have more of `asks` than of the forms `right` and than `known` allows.
fn more_than_known(asks: &[&str], right: &[&str], known: &[(&str, usize, &str)]) -> Vec<String> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        // A call can be on several lines.
        let text: String = text.split_whitespace().collect();
        let count = |of: &[&str]| -> usize { of.iter().map(|one| text.matches(one).count()).sum() };
        let asks = count(asks) - count(right);
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        let may = known.iter().find(|(file, ..)| *file == name);
        let may = may.map_or(0, |(_, count, _)| *count);
        // Fewer is no fault: what is taken away needs no change here.
        if asks > may {
            wrong.push(format!("{name}: {asks}, and {may} are known"));
        }
    }
    wrong
}

#[test]
fn nothing_in_a_pane_gives_the_keyboard_to_the_first_of_a_key_in_the_window() {
    let wrong = more_than_known(&WHOLE_WINDOW, &[WITH_PANE], EXCEPT);
    assert!(
        wrong.is_empty(),
        "use `pane_view::focus`, or say in this list why the first of the window is right: {wrong:#?}"
    );
}

/// What hangs a list on the first of a key in the whole window.
const HANGS: [&str; 3] = [".anchored(", ".anchored_fit(", ".anchored_backdrop("];

/// The files whose lists hang on a key without a pane, how often, and why that is there once.
const HUNG: &[(&str, usize, &str)] = &[
    ("diff_panel.rs", 2, "the pane is in the key"),
    ("mentions.rs", 1, "the pane is in the key"),
    ("navigate_view.rs", 4, "the pane is in the key"),
    (
        "git_actions/repositories.rs",
        2,
        "the card beside the panes is there once",
    ),
    ("plan.rs", 2, "a plan's id is its own"),
    ("find_view.rs", 1, "the list of threads is there once"),
    ("release_view.rs", 1, "the list of threads is there once"),
    (
        "voice_device_view.rs",
        2,
        "the settings lie over the window",
    ),
];

#[test]
fn no_list_in_a_pane_hangs_on_the_first_of_a_key_in_the_window() {
    let with_pane = HANGS.map(|hang| format!("{hang}pane_view::way_back("));
    let with_pane = with_pane.each_ref().map(String::as_str);
    let wrong = more_than_known(&HANGS, &with_pane, HUNG);
    assert!(
        wrong.is_empty(),
        "use `pane_view::opens` and `way_back`, or say in this list why its key is there once: {wrong:#?}"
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

/// The box `[x, y, w, h]` of the only one with this path.
fn only(runtime: &Runtime<App>, path: &str) -> [f32; 4] {
    let end = format!("/{path}");
    let elements = runtime.elements();
    let mut found = elements.iter().filter(|one| one.path.ends_with(&end));
    let one = found.next().unwrap_or_else(|| panic!("there is no {path}"));
    assert!(found.next().is_none(), "one {path}");
    one.rect
}

/// Presses a button in a pane, whose list then hangs on it.
fn hangs(runtime: &mut Runtime<App>, pane: PaneId, button: &str, list: &str) {
    press(runtime, pane, button);
    let path = path_in(runtime, pane, button).expect("the button");
    let (x, y) = runtime.find(&path).expect("its place");
    let [left, top, wide, high] = only(runtime, list);
    assert!(
        left - 20.0 <= x && x <= left + wide + 20.0,
        "{list} at {left}, {wide} wide, and {button} at {x}"
    );
    let away = (top - y).max(y - top - high);
    // The line of an issue's labels is two lines in a narrow pane, and its list is under both.
    assert!(
        (0.0..64.0).contains(&away),
        "{list} at {top}, {high} high, and {button} at {y}"
    );
    // A press beside the list closes it, on the button too.
    press(runtime, pane, button);
    let end = format!("/{list}");
    let open = runtime
        .elements()
        .iter()
        .any(|one| one.path.ends_with(&end));
    assert!(!open, "{list} is still there");
}

#[test]
fn the_warnings_of_a_turn_open_at_the_line_of_their_own_pane() {
    let mut runtime = scene("beside-warnings");
    for thread in ["t4", "t3"] {
        let pane = main_of(&runtime).pane_of(thread).expect("a pane");
        hangs(&mut runtime, pane, "turn-warnings", "turn-warnings-list");
    }
}

#[test]
fn the_lists_of_an_issue_open_in_the_pane_where_they_were_asked_for() {
    let mut runtime = scene("issue-beside");
    let main = main_mut(&mut runtime);
    let link = main.linked_issues().first().cloned().expect("a link");
    main.open_beside("t3", Direction::Right);
    let right = main.pane_of("t3").expect("a pane");
    main.in_pane(right, |main| main.open_linked_issue(&link));
    let threads = serde_json::json!({"threads": []});
    issues_scenes::answer(main, "issues.linkedThreads", Ok(threads));
    issues_scenes::answer(main, "issues.detail", Ok(issues_scenes::detail()));
    settle(&mut runtime);
    let main = main_of(&runtime);
    let shows = |main: &Main| matches!(main.surface(), Some(Surface::Issue { .. }));
    let panes = main.panes().into_iter();
    let panes = panes.filter(|pane| main.with_pane(*pane, shows) == Some(true));
    let panes: Vec<PaneId> = panes.collect();
    assert_eq!(panes.len(), 2);
    for pane in panes.into_iter().rev() {
        hangs(&mut runtime, pane, "issue-actions", "issue-menu");
        hangs(&mut runtime, pane, "issue-labels", "issue-menu");
    }
}

#[test]
fn the_lists_of_two_pages_side_by_side_hang_on_their_own_buttons() {
    let mut runtime = scene("tools");
    let main = main_mut(&mut runtime);
    let left = main.pane();
    main.open_page(Page::Issues);
    let shown = main.tab_pane().and_then(|pane| pane.active.clone());
    main.split_tab(&shown.expect("the page's tab"), Direction::Right);
    let right = main.pane();
    assert_ne!(left, right);
    main.focus_pane(left);
    main.open_page(Page::Pulls);
    assert_eq!(main.page(), Some(Page::Pulls));
    settle(&mut runtime);
    let of = |pane| main_of(&runtime).with_pane(pane, Main::page);
    assert_eq!(of(right), Some(Some(Page::Issues)));
    for pane in [right, left] {
        hangs(&mut runtime, pane, "saved-views", "views-menu");
    }
    for button in ["pull-filters", "pull-sort"] {
        hangs(&mut runtime, left, button, "pull-menu");
    }
    for button in ["issue-filters", "issue-sort"] {
        hangs(&mut runtime, right, button, "issue-menu");
    }
    // What a line of the filters opens is beside that line.
    for (pane, button, line, list) in [
        (left, "pull-filters", "pulls-labels", "pull-submenu"),
        (right, "issue-filters", "filter-labels", "issue-submenu"),
    ] {
        press(&mut runtime, pane, button);
        runtime.click(line);
        settle(&mut runtime);
        let (_, y) = runtime.find(line).expect("the line");
        let [_, top, _, high] = only(&runtime, list);
        assert!(
            top - 20.0 <= y && y <= top + high,
            "{list} at {top}, {high} high, and {line} at {y}"
        );
        press(&mut runtime, pane, button);
    }
}
