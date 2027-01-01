//! Every pane has the same keys for the same things. What gives the keyboard to one says in which
//! pane: without it the leftmost has it, and the next words go to that one's agent or shell.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::workflows::Scope;
use talia_native::app::{App, Main, PaneId};
use talia_native::issues_scenes;
use talia_native::workflows_scenes;
use talia_native_client::Action;
use talia_native_client::events::Author;
use talia_native_client::shell::ThreadState;
use talia_native_client::tabs::{Direction, Where};
use talia_native_client::thread::{Kind, RunStatus};

use crate::panes::{both, main_mut, path_in, press};
use crate::requests::resolve;
use crate::server::now;
use crate::terminal::{answer, calls};
use crate::wake_keys::sources;
use crate::window::{actions, main_of, stops_of};
use crate::{scene, scene_timed, settle};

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
    ("own_page_view.rs", 1, "the pane is in the key"),
    ("opened.rs", 1, "for what lies over the window"),
    (
        "left.rs",
        4,
        "of a key's lists one is open, the card that floats is there once, and so is the button \
         over the settings that opened a list, which is asked for in one way after the keys and in \
         another after the pointer",
    ),
    (
        "plan.rs",
        2,
        "of the plans' lists one is open, and a dialog",
    ),
    ("tidy_view.rs", 1, "the pane is in the key"),
    (
        "tabs_view.rs",
        2,
        "one device's tab is renamed at a time: leaving the field ends it",
    ),
    ("row_menu.rs", 1, "the list of threads is there once"),
    ("sidebar.rs", 1, "the button that hides or shows the list"),
    ("diff_panel.rs", 1, "the pane is in the key"),
    (
        "app/threads/menu.rs",
        1,
        "the row's title as a field: the list of threads is there once",
    ),
    (
        "pressure_view.rs",
        2,
        "the foot of the list of threads is there once, and its list lies over the window",
    ),
    (
        "everything_view.rs",
        4,
        "the foot of the list of threads is there once, and its list lies over the window",
    ),
    (
        "usage_segment_view.rs",
        3,
        "the usage page lies over the window, and one login's pop-up is open at a time",
    ),
    ("shortcuts_view.rs", 5, "the settings lie over the window"),
    (
        "shortcuts_when_view.rs",
        1,
        "the settings lie over the window",
    ),
    (
        "model_picker_view.rs",
        1,
        "the list of a setting: the settings are in no pane, and one list is open",
    ),
    ("model_place_view.rs", 1, "the same list, when it opens"),
    (
        "preferences_view.rs",
        2,
        "the settings lie over the window: its search and the sign that opens it",
    ),
    (
        "settings_page.rs",
        4,
        "the settings are in no pane and there once: their search, their lines and themselves",
    ),
    (
        "settings_list_view.rs",
        1,
        "the settings are there once: their search, when it is cleared",
    ),
    (
        "settings_scope_view.rs",
        2,
        "the settings are there once, and each menu of the sentence has a button of its own",
    ),
    (
        "app/search_history.rs",
        2,
        "the search of the list of threads is there once",
    ),
    (
        "short_list/top.rs",
        3,
        "the search of the list of threads is there once",
    ),
    (
        "find_view.rs",
        4,
        "the search of the list of threads is there once",
    ),
    ("row_layout_view.rs", 1, "the settings lie over the window"),
    (
        "app/report_box.rs",
        1,
        "the report box is there once, over the window",
    ),
    (
        "app/notices.rs",
        1,
        "the window's own way back, which has no pane",
    ),
    (
        "theme_collections.rs",
        1,
        "the settings lie over the window",
    ),
    ("themes_view.rs", 2, "the settings lie over the window"),
    ("voice_keys_view.rs", 1, "the settings lie over the window"),
    ("voice_words_view.rs", 1, "the settings lie over the window"),
    (
        "browse_view.rs",
        3,
        "the dialogs that find files lie over the window",
    ),
    ("palette_view.rs", 3, "the palette lies over the window"),
    ("plan.rs", 1, "a dialog"),
    ("sign_in_terminal_view.rs", 3, "a dialog"),
    (
        "environments.rs",
        1,
        "the foot of the list of threads is there once",
    ),
    ("add_project.rs", 1, "a dialog"),
    ("app/ssh.rs", 2, "a dialog"),
    ("saved_views_view.rs", 2, "a dialog"),
    ("thread_pulls_view.rs", 1, "a dialog"),
    ("draw_view.rs", 2, "a dialog"),
    ("usage_rest_view.rs", 1, "a dialog"),
    (
        "usage_view.rs",
        1,
        "the page itself, in the place of the panes",
    ),
    ("upkeep_view.rs", 1, "the settings lie over the window"),
    ("starts_view/create.rs", 1, "a dialog"),
    (
        "project_setup_view/actions.rs",
        2,
        "a page in the place of the panes",
    ),
    (
        "web_engine/linux.rs",
        1,
        "the key of a running app is a number of its own",
    ),
];

/// The shared closing layer hangs on what its caller names, so each caller counts as one that hangs.
fn through_scrims(text: &str) -> String {
    let mut parts = text.split("floats::scrim(");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        // The first argument is its own key.
        let (_, anchor) = part.split_once(',').expect("a scrim names its anchor");
        out.push_str(".anchored_backdrop(");
        out.push_str(anchor);
    }
    out
}

/// The files that have more of `asks` than of the forms `right` and than `known` allows.
fn more_than_known(asks: &[&str], right: &[&str], known: &[(&str, usize, &str)]) -> Vec<String> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        // A call can be on several lines.
        let text = through_scrims(&text.split_whitespace().collect::<String>());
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
    (
        "comment_help_view.rs",
        1,
        "the key was made with the pane when the field took the caret",
    ),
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
        "pressure_view.rs",
        2,
        "the foot of the list of threads is there once",
    ),
    (
        "everything_view.rs",
        2,
        "the foot of the list of threads is there once",
    ),
    (
        "voice_device_view.rs",
        2,
        "the settings lie over the window",
    ),
    (
        "settings_scope_view.rs",
        1,
        "the settings are there once, and each menu of the sentence has a key of its own",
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
    // A press is for the pane under the pointer.
    runtime.pointer_move(x, y);
    settle(runtime);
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
    press(&mut runtime, right, "pill-answer");
    write(&mut runtime, "Neither");
    let (other, own) = written(&runtime, (left, right));
    assert_eq!((other.as_str(), own.as_str()), ("", ""));
    let answers = [left, right].map(|pane| {
        let pane = main_of(&runtime).pane_ref(pane).expect("a pane");
        pane.answer_field.text.to_string()
    });
    assert_eq!(answers, ["", "Neither"]);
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
    main.hear_terminals(&json!({"type": "snapshot", "terminals": []}));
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
    crate::beside::panel_to_tabs(main);
    main.open_beside("t3", Direction::Right);
    let right = main.pane_of("t3").expect("a pane");
    main.in_pane(right, |main| main.open_linked_issue(&link));
    crate::beside::panel_to_tabs(main);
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

/// The issues in the right pane, and the pull requests in the left one, which is worked in.
fn two_pages(runtime: &mut Runtime<App>) -> (PaneId, PaneId) {
    let main = main_mut(runtime);
    let left = main.pane();
    main.open_page(Page::Issues);
    let shown = main.tab_pane().and_then(|pane| pane.active.clone());
    main.move_windows(&[shown.expect("the page's tab")], Where::Panel);
    let right = main.pane();
    assert_ne!(left, right);
    main.focus_pane(left);
    main.open_page(Page::Pulls);
    assert_eq!(main.page(), Some(Page::Pulls));
    settle(runtime);
    (left, right)
}

/// Escape gives the keyboard back to the button that opened the menu, and not to the first of its
/// key in the window.
#[test]
fn escape_gives_the_keyboard_back_to_the_button_of_its_own_pane() {
    let mut runtime = scene("tools");
    let (left, right) = two_pages(&mut runtime);
    for pane in [right, left] {
        press(&mut runtime, pane, "saved-views");
        key(&mut runtime, Key::Down);
        let held = |runtime: &Runtime<App>| {
            let held = runtime.elements().into_iter().find(|one| one.focused);
            held.map(|one| one.path.to_string()).unwrap_or_default()
        };
        assert!(held(&runtime).contains("/views-menu/"), "{pane:?}");
        key(&mut runtime, Key::Escape);
        assert!(runtime.find("views-menu").is_none(), "{pane:?}");
        let at = held(&runtime);
        let place = main_of(&runtime).pane_ref(pane).expect("a pane").place();
        let own = at.contains(&format!("pane:{place}/")) && at.ends_with("/saved-views");
        assert!(own, "{pane:?}: the keyboard is at {at}");
    }
}

/// So does a second press on it, and one beside the menu.
#[test]
fn a_second_press_gives_the_keyboard_back_to_the_button_of_its_own_pane() {
    let mut runtime = scene("tools");
    let (left, right) = two_pages(&mut runtime);
    for pane in [right, left] {
        press(&mut runtime, pane, "saved-views");
        assert!(runtime.find("views-menu").is_some(), "{pane:?}");
        press(&mut runtime, pane, "saved-views");
        assert!(runtime.find("views-menu").is_none(), "{pane:?}");
        let held = runtime.elements().into_iter().find(|one| one.focused);
        let at = held.map(|one| one.path.to_string()).unwrap_or_default();
        let place = main_of(&runtime).pane_ref(pane).expect("a pane").place();
        let own = at.contains(&format!("pane:{place}/")) && at.ends_with("/saved-views");
        assert!(own, "{pane:?}: the keyboard is at {at}");
    }
}

#[test]
fn the_lists_of_two_pages_side_by_side_hang_on_their_own_buttons() {
    let mut runtime = scene("tools");
    let (left, right) = two_pages(&mut runtime);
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

/// Another link than any that the scenes have.
const LINK: &str = "https://example.invalid/caret";

/// How a person presses in a pane without giving anything there the caret.
#[derive(Clone, Copy, Debug)]
enum Pressed {
    Link,
    /// The right button, and Escape for the list that opens.
    Secondary,
}

const PRESSES: [Pressed; 2] = [Pressed::Link, Pressed::Secondary];

/// An answer with a link in the right thread, beside whatever else it shows.
fn with_a_link(runtime: &mut Runtime<App>) {
    let main = main_mut(runtime);
    let mut view = main.view.clone();
    let mut beside = (*view.beside).clone();
    let one = beside.get_mut("t3").expect("the right thread");
    let thread = Arc::make_mut(&mut one.thread);
    let mut item = (*thread.items[0]).clone();
    item.id = "with-a-link".to_owned();
    item.kind = Kind::Assistant {
        text: format!("It is in [the manual]({LINK})."),
        streaming: false,
    };
    let mut items = thread.items.to_vec();
    items.push(Arc::new(item));
    thread.items = items.into();
    view.beside = beside.into();
    main.show_at_once(view);
    settle(runtime);
}

/// The caret, or whatever has the focus, is in this pane.
fn has_caret(runtime: &mut Runtime<App>, pane: PaneId) -> bool {
    let key = { main_of(runtime).pane_ref(pane) }.map(|pane| format!("pane:{}", pane.place()));
    let key = key.expect("a pane");
    let mut there = false;
    runtime.update(|_, tx| there = tx.focus_within(&key));
    there
}

fn press_the_link(runtime: &mut Runtime<App>, pressed: Pressed) {
    let (x, y) = runtime.find(LINK).expect("the link");
    runtime.pointer_move(x, y);
    settle(runtime);
    match pressed {
        Pressed::Link => {
            runtime.click(LINK);
            settle(runtime);
        }
        Pressed::Secondary => {
            secondary(runtime, LINK);
            assert!(main_of(runtime).link_menu().is_some());
            key(runtime, Key::Escape);
            assert!(main_of(runtime).link_menu().is_none());
        }
    }
}

/// A key with ⌘ or Ctrl, and with Alt.
fn held(runtime: &mut Runtime<App>, key: Key, alt: bool) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        logo: mac,
        ctrl: !mac,
        alt,
        ..Mods::default()
    };
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

/// The second choice of the question whose field has the caret.
fn second_choice(runtime: &mut Runtime<App>) {
    let mods = Mods {
        alt: true,
        ..Mods::default()
    };
    let key = Key::Text("2".to_owned());
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

/// An answer in each thread names the other one: "beside-streaming" has t1 left and t3 right. A
/// run works in the ones of `running`.
fn with_links_to_each_other(running: [bool; 2]) -> Runtime<App> {
    each_with("beside-streaming", running, link_to)
}

fn link_to(other: &str) -> Kind {
    Kind::Assistant {
        text: format!("It is in [the other](t3-thread://v1/{other})."),
        streaming: false,
    }
}

/// The same in this scene and with this, which names the thread it is given.
fn each_with(name: &str, running: [bool; 2], names: impl Fn(&str) -> Kind) -> Runtime<App> {
    let mut runtime = scene(name);
    let main = main_mut(&mut runtime);
    let mut view = main.view.clone();
    let mut beside = (*view.beside).clone();
    let left = view.thread.as_mut().expect("the left thread");
    let right = &mut beside.get_mut("t3").expect("the right thread").thread;
    for (thread, to, runs) in [(left, "t3", running[0]), (right, "t1", running[1])] {
        let thread = Arc::make_mut(thread);
        let mut item = (*thread.items[0]).clone();
        item.id = "with-a-link".to_owned();
        item.kind = names(to);
        let mut items = thread.items.to_vec();
        items.push(Arc::new(item));
        thread.items = items.into();
        let mut all = thread.runs.to_vec();
        for run in &mut all {
            run.status = if runs {
                RunStatus::Running
            } else {
                RunStatus::Completed
            };
        }
        thread.runs = all.into();
    }
    view.beside = beside.into();
    // The line in the list of threads says it too.
    let mut shell = (*view.shell).clone();
    for row in &mut shell.threads {
        let runs = match row.id.as_str() {
            "t1" => running[0],
            "t3" => running[1],
            _ => continue,
        };
        let row = Arc::make_mut(row);
        row.turn_over = false;
        row.state = if runs {
            ThreadState::Working
        } else {
            ThreadState::Idle
        };
    }
    view.shell = Arc::new(shell);
    main.show_at_once(view);
    settle(&mut runtime);
    runtime
}

const TO_LEFT: &str = "t3-thread://v1/t1";
const TO_RIGHT: &str = "t3-thread://v1/t3";

/// The threads that were sent a message.
fn sent(runtime: &Runtime<App>) -> Vec<String> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Send { thread, .. } => Some(thread.clone()),
        _ => None,
    });
    sent.collect()
}

fn picked(runtime: &Runtime<App>, pane: PaneId) -> Vec<String> {
    let answer = main_of(runtime).with_pane(pane, Main::answer);
    answer.flatten().expect("a question").selected
}

#[test]
fn a_press_beside_the_caret_does_not_send_the_message_that_is_half_written_there() {
    for pressed in PRESSES {
        for alt in [false, true] {
            let mut runtime = scene("beside-streaming");
            with_a_link(&mut runtime);
            let (left, right) = both(&runtime);
            press(&mut runtime, right, "message");
            write(&mut runtime, "half");
            press(&mut runtime, left, "message");
            write(&mut runtime, "own");
            assert!(has_caret(&mut runtime, left));
            press_the_link(&mut runtime, pressed);
            assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
            assert!(!has_caret(&mut runtime, left), "{pressed:?}");
            held(&mut runtime, Key::Enter, alt);
            assert_eq!(sent(&runtime), [""; 0], "{pressed:?} {alt}");
            // Nor is anything typed where nobody looks.
            write(&mut runtime, "x");
            let (other, own) = written(&runtime, (left, right));
            assert_eq!(other, "own", "{pressed:?} {alt}");
            assert!(own == "half" || own == "halfx", "{pressed:?} {alt}: {own}");
        }
    }
}

/// As the web app, which gives the field of the thread that a link opens the caret.
#[test]
fn a_link_to_the_thread_beside_takes_the_caret_there_and_no_key_reaches_the_one_that_was_left() {
    for to_left in [true, false] {
        for running in [[true, false], [false, true], [true, true], [false, false]] {
            for words in ["", "half"] {
                let said = format!("to the left {to_left}, running {running:?}, words {words:?}");
                let mut runtime = with_links_to_each_other(running);
                let (left, right) = both(&runtime);
                let (from, to, link) = if to_left {
                    (right, left, TO_LEFT)
                } else {
                    (left, right, TO_RIGHT)
                };
                press(&mut runtime, from, "message");
                write(&mut runtime, words);
                assert!(has_caret(&mut runtime, from), "{said}");

                runtime.click(link);
                settle(&mut runtime);
                assert_eq!(main_of(&runtime).keyboard_pane(), to, "{said}");
                assert!(has_caret(&mut runtime, to), "{said}");
                assert!(!has_caret(&mut runtime, from), "{said}");

                // Neither sends the words that wait there, nor stops the run there.
                key(&mut runtime, Key::Enter);
                assert_eq!(sent(&runtime), [""; 0], "{said}");
                write(&mut runtime, "x");
                assert_eq!(
                    written(&runtime, (from, to)),
                    (words.into(), "x".into()),
                    "{said}"
                );
                key(&mut runtime, Key::Escape);
                let left_one = if to_left { "t3" } else { "t1" };
                assert_eq!(stops_of(&runtime, left_one).len(), 0, "{said}");
                assert_eq!(written(&runtime, (from, to)).0, words, "{said}");

                // With the caret there Escape is that run's.
                if words.is_empty() {
                    press(&mut runtime, from, "message");
                    key(&mut runtime, Key::Escape);
                    let runs = running[usize::from(to_left)];
                    let stops = stops_of(&runtime, left_one).len();
                    assert_eq!(stops, usize::from(runs), "{said}");
                }
            }
        }
    }
}

/// A subagent takes no messages.
#[test]
fn a_link_to_a_thread_without_a_field_takes_the_caret_away_all_the_same() {
    for words in ["", "half"] {
        let mut runtime = each_with("beside-streaming", [true, true], link_to);
        crate::runs_under(&mut runtime, "t3", "t2");
        let (left, right) = both(&runtime);
        press(&mut runtime, left, "message");
        write(&mut runtime, words);
        assert!(has_caret(&mut runtime, left), "{words:?}");

        runtime.click(TO_RIGHT);
        settle(&mut runtime);
        assert_eq!(main_of(&runtime).keyboard_pane(), right, "{words:?}");
        assert!(!has_caret(&mut runtime, left), "{words:?}");
        write(&mut runtime, "x");
        key(&mut runtime, Key::Enter);
        key(&mut runtime, Key::Escape);
        assert_eq!(sent(&runtime), [""; 0], "{words:?}");
        assert_eq!(stops_of(&runtime, "t1").len(), 0, "{words:?}");
        assert_eq!(written(&runtime, (left, right)).0, words);
        assert_eq!(main_of(&runtime).keyboard_pane(), right, "{words:?}");
    }
}

#[test]
fn a_thread_named_in_a_sent_message_takes_the_caret_too() {
    let mut runtime = each_with("beside-streaming", [true, true], |other| Kind::User {
        steer: None,
        text: "As in [the other](t3-context://v1/thread/a).".to_owned(),
        attachments: Vec::new(),
        context: json!({"records": [{"kind": "thread", "contextId": "a", "threadId": other}]}),
        retried: false,
        author: Author::You,
        fresh: false,
        script: None,
        switch: None,
    });
    let (left, right) = both(&runtime);
    press(&mut runtime, left, "message");
    // The first in the window, which is the left thread's.
    runtime.click("t3-context://v1/thread/a");
    settle(&mut runtime);
    assert!(has_caret(&mut runtime, right));
    write(&mut runtime, "x");
    key(&mut runtime, Key::Escape);
    let (here, there) = written(&runtime, (left, right));
    assert_eq!((there.as_str(), here.as_str()), ("x", ""));
    assert_eq!(stops_of(&runtime, "t1").len(), 0);
}

/// A thread that is open nowhere takes the place of the one with the link, and has the caret.
#[test]
fn a_link_to_a_thread_that_is_not_open_gives_its_field_the_caret() {
    let mut runtime = with_links_to_each_other([true, true]);
    let (left, right) = both(&runtime);
    press(&mut runtime, right, "message");
    write(&mut runtime, "half");
    main_mut(&mut runtime).in_pane(left, |main| main.open_thread("t4"));
    settle(&mut runtime);
    press(&mut runtime, right, "message");
    assert_eq!(main_of(&runtime).pane_of("t1"), None);
    runtime.click(TO_LEFT);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    let here = main_of(&runtime).keyboard_pane();
    assert!(has_caret(&mut runtime, here));
    write(&mut runtime, "x");
    key(&mut runtime, Key::Escape);
    assert_eq!(main_of(&runtime).draft.text.to_string(), "x");
    assert_eq!(stops_of(&runtime, "t3").len(), 0);
    main_mut(&mut runtime).open_thread("t3");
    assert_eq!(main_of(&runtime).draft.text.to_string(), "half");
}

#[test]
fn a_press_beside_the_caret_does_not_let_a_digit_answer_the_question_there() {
    for pressed in PRESSES {
        let mut runtime = scene("beside-question");
        with_a_link(&mut runtime);
        let (left, right) = both(&runtime);
        press(&mut runtime, left, "message");
        press_the_link(&mut runtime, pressed);
        second_choice(&mut runtime);
        assert_eq!(picked(&runtime, right), [""; 0], "{pressed:?}");
        // With the caret in its answer it is that question's.
        press(&mut runtime, right, "pill-answer");
        runtime.frame(1.0);
        second_choice(&mut runtime);
        assert_eq!(picked(&runtime, right).len(), 1, "{pressed:?}");
    }
}

#[test]
fn a_press_beside_a_shell_takes_the_keys_from_it() {
    for pressed in PRESSES {
        let mut runtime = scene("beside-streaming");
        with_a_link(&mut runtime);
        let (left, right) = both(&runtime);
        main_mut(&mut runtime).hear_terminals(&json!({"type": "snapshot", "terminals": []}));
        main_mut(&mut runtime).in_pane(left, |main| {
            main.open_surface(Surface::Terminal("term-1".to_owned()));
        });
        settle(&mut runtime);
        answer(&mut runtime);
        let shell = main_of(&runtime).panes().into_iter();
        let shell = { shell.filter(|pane| *pane != right) }
            .find(|pane| path_in(&runtime, *pane, SHELL).is_some())
            .expect("the shell of t1");
        press(&mut runtime, shell, SHELL);
        assert_eq!(next_goes_to(&mut runtime), "t1");
        let before = calls(&runtime, "terminal.write").len();
        press_the_link(&mut runtime, pressed);
        write(&mut runtime, "a");
        assert_eq!(
            calls(&runtime, "terminal.write").len(),
            before,
            "{pressed:?}"
        );
        // The pane that was pressed is the one whose tab is closed; the shell stays.
        held(&mut runtime, Key::Command('w'), false);
        assert!(path_in(&runtime, shell, SHELL).is_some(), "{pressed:?}");
        assert_eq!(main_of(&runtime).pane_of("t3"), None, "{pressed:?}");
    }
}

/// A notification or another machine can give a pane the keyboard while somebody types beside it.
#[test]
fn a_key_is_for_the_pane_with_the_caret_when_another_got_the_keyboard_without_a_press() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    press(&mut runtime, right, "message");
    write(&mut runtime, "half");
    press(&mut runtime, left, "message");
    write(&mut runtime, "own");
    main_mut(&mut runtime).focus_pane(right);
    settle(&mut runtime);
    held(&mut runtime, Key::Enter, true);
    assert_eq!(sent(&runtime), ["t1"]);

    let mut runtime = scene("beside-question");
    let (left, right) = both(&runtime);
    press(&mut runtime, left, "message");
    main_mut(&mut runtime).focus_pane(right);
    settle(&mut runtime);
    second_choice(&mut runtime);
    assert_eq!(picked(&runtime, right), [""; 0]);
}

/// What waits for the caret to come back from a menu wakes nobody while the menu is open, nor once
/// it is closed, however long it was open.
#[test]
fn nothing_wakes_for_a_caret_that_is_away() {
    let wakes = |runtime: &mut Runtime<App>, when: &str| {
        // Past the one look that a press asks for.
        settle(runtime);
        runtime.frame(0.1);
        settle(runtime);
        let soon = std::time::Duration::from_millis(60);
        let mut next = runtime.next_wake();
        // A clock on the page that is about to show its next second is far off after it. What
        // looks again and again is not.
        if let Some(due) = next.filter(|next| *next <= soon) {
            std::thread::sleep(due);
            runtime.frame(due.as_secs_f64());
            settle(runtime);
            next = runtime.next_wake();
        }
        assert!(next.is_none_or(|next| next > soon), "{when}: {next:?}");
    };
    for seconds in [1.0, 11.0] {
        // What is to be done at a time of day is asked for by it: the scene's own is long past.
        let mut runtime = scene_timed("beside-question", talia_native::clock);
        wakes(&mut runtime, "before anything");
        with_a_link(&mut runtime);
        let (left, right) = both(&runtime);
        press(&mut runtime, left, "message");
        press_the_link(&mut runtime, Pressed::Link);
        wakes(&mut runtime, "after a link");

        press(&mut runtime, left, "message");
        secondary(&mut runtime, LINK);
        assert!(main_of(&runtime).link_menu().is_some());
        wakes(&mut runtime, "with a menu");
        runtime.frame(seconds);
        wakes(&mut runtime, "with a menu, later");
        assert_eq!(main_of(&runtime).keyboard_pane(), right);
        key(&mut runtime, Key::Escape);
        wakes(&mut runtime, "after the menu");
        assert!(!has_caret(&mut runtime, left), "{seconds}");
        assert_eq!(main_of(&runtime).keyboard_pane(), right, "{seconds}");
        // Who then goes there is there.
        press(&mut runtime, left, "message");
        assert!(has_caret(&mut runtime, left), "{seconds}");
        assert_eq!(main_of(&runtime).keyboard_pane(), left, "{seconds}");
    }
}

/// A dialog over the panes gives the caret back to the pane it came from. The pane that got the
/// keyboard meanwhile, as from a notification, keeps it.
#[test]
fn a_dialog_that_closes_takes_no_keyboard_from_the_pane_that_got_it_meanwhile() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    press(&mut runtime, left, "message");
    main_mut(&mut runtime).open_snooze_form("t1", now());
    settle(&mut runtime);
    assert!(!has_caret(&mut runtime, left), "it is in the dialog");
    main_mut(&mut runtime).focus_pane(right);
    settle(&mut runtime);
    key(&mut runtime, Key::Escape);
    runtime.frame(0.1);
    settle(&mut runtime);
    assert!(main_of(&runtime).snooze_form().is_none());
    assert_eq!(main_of(&runtime).keyboard_pane(), right);
    assert!(!has_caret(&mut runtime, left));
}

/// Plain words take the caret from the pane beside at once, and a note stays that a menu may give it
/// back: who then walks into that pane with Tab stays in it.
#[test]
fn the_caret_stays_where_tab_took_it_after_words_were_pressed_beside_it() {
    let mut runtime = scene("beside-streaming");
    with_a_link(&mut runtime);
    let (left, right) = both(&runtime);
    press(&mut runtime, left, "message");
    // Before the link: "It is in ".
    let (x, y) = runtime.find(LINK).expect("the link");
    let elements = runtime.elements();
    let words = elements
        .iter()
        .filter(|one| one.rect[0] < x && one.path.contains("with-a-link"));
    let start = words.map(|one| one.rect[0]).fold(0.0, f32::max);
    let at = start + 6.0;
    runtime.pointer_move(at, y);
    settle(&mut runtime);
    runtime.pointer_down(at, y);
    runtime.pointer_up(at, y);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).keyboard_pane(), right);
    assert!(!has_caret(&mut runtime, left));
    let mut steps = 0;
    while !has_caret(&mut runtime, left) {
        steps += 1;
        assert!(steps < 200, "Tab never comes to the left pane");
        runtime.key(KeyEvent::from(Key::Tab));
        runtime.frame(crate::FRAME);
    }
    runtime.frame(0.1);
    settle(&mut runtime);
    assert!(has_caret(&mut runtime, left));
    assert_eq!(main_of(&runtime).keyboard_pane(), left);
}

/// How what has the focus in the left pane goes away.
#[derive(Clone, Copy, Debug)]
enum Gone {
    /// A page is opened in the pane.
    Page,
    /// A menu, and a dialog, over the pane closes.
    Menu,
    Dialog,
    /// The approval is answered in another client.
    Card,
    /// Another client deletes the thread: its side goes.
    Pane,
}

/// Gives the focus to something in the left pane and takes that away.
fn take_away(runtime: &mut Runtime<App>, gone: Gone) {
    let (left, right) = both(runtime);
    if matches!(gone, Gone::Card) {
        // As a person comes to it without a pointer.
        let mut ways = Vec::new();
        while !ways
            .last()
            .is_some_and(|path: &String| path.ends_with("approve"))
        {
            assert!(
                ways.len() < 200,
                "Tab never comes to the approval: {ways:?}"
            );
            runtime.key(KeyEvent::from(Key::Tab));
            runtime.frame(crate::FRAME);
            runtime.update(|_, tx| ways.push(tx.focused().unwrap_or_default().to_owned()));
        }
        settle(runtime);
    } else {
        press(runtime, left, "message");
    }
    assert!(has_caret(runtime, left), "{gone:?}");
    let delete = |main: &mut Main| {
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        shell.threads.retain(|row| row.id != "t1");
        main.show_at_once(view);
    };
    match gone {
        Gone::Page => main_mut(runtime).open_page(Page::Pulls),
        Gone::Menu => {
            main_mut(runtime).open_title_menu("t1", None, now());
            settle(runtime);
            key(runtime, Key::Down);
            key(runtime, Key::Escape);
        }
        Gone::Dialog => {
            main_mut(runtime).open_snooze_form("t1", now());
            settle(runtime);
            key(runtime, Key::Escape);
        }
        Gone::Card => {
            let main = main_mut(runtime);
            let mut view = main.view.clone();
            let thread = Arc::make_mut(view.thread.as_mut().expect("the left thread"));
            let mut items = thread.items.to_vec();
            for item in &mut items {
                if matches!(&item.kind, Kind::Approval(one) if one.waiting.pending) {
                    resolve(&mut Arc::make_mut(item).kind);
                }
            }
            thread.items = items.into();
            main.show_at_once(view);
        }
        Gone::Pane => delete(main_mut(runtime)),
    }
    settle(runtime);
    assert!(!has_caret(runtime, right), "{gone:?}");
    // What closes over the pane gives the focus back.
    if matches!(gone, Gone::Menu | Gone::Dialog) {
        assert!(has_caret(runtime, left), "{gone:?}");
    }
}

/// Finding 224. Rune gives the focus of what goes away to what comes next in the window.
#[test]
fn what_goes_away_in_a_pane_leaves_the_keyboard_to_nothing_in_the_one_beside() {
    let ways = [Gone::Page, Gone::Menu, Gone::Dialog, Gone::Card, Gone::Pane];
    for gone in ways {
        let mut runtime = scene("beside-streaming");
        if matches!(gone, Gone::Card) {
            let asks = main_of(&scene("approval")).view.thread.clone();
            let main = main_mut(&mut runtime);
            let mut view = main.view.clone();
            view.thread = asks;
            main.show_at_once(view);
            settle(&mut runtime);
        }
        let (_, right) = both(&runtime);
        take_away(&mut runtime, gone);
        let alone = main_of(&runtime).panes().len() == 1;
        assert_eq!(alone, matches!(gone, Gone::Pane), "{gone:?}");
        // The only pane that is left has the keyboard, but no button of it.
        let fronted = main_of(&runtime).keyboard_pane() == right;
        assert_eq!(fronted, alone, "{gone:?}");
        key(&mut runtime, Key::Text(" ".to_owned()));
        assert!(stops_of(&runtime, "t3").is_empty(), "{gone:?}");
        assert_eq!(sent(&runtime), [""; 0], "{gone:?}");
        if alone {
            // Escape and ⌘W are now for the one conversation of the window, as if it had been
            // opened alone.
            continue;
        }
        key(&mut runtime, Key::Escape);
        held(&mut runtime, Key::Command('w'), false);
        let main = main_of(&runtime);
        assert_eq!(main.pane_of("t3"), Some(right), "{gone:?}");
        assert!(stops_of(&runtime, "t3").is_empty(), "{gone:?}");
        assert_eq!(sent(&runtime), [""; 0], "{gone:?}");
    }
}

/// Without a pane beside it the focus goes to what is next, as ever.
#[test]
fn what_goes_away_in_the_only_pane_hands_the_keyboard_on() {
    let mut runtime = scene("tabs");
    runtime.click("message");
    settle(&mut runtime);
    main_mut(&mut runtime).open_page(Page::Pulls);
    settle(&mut runtime);
    assert!(runtime.has_focus());
}
