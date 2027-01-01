//! Every pane has the same keys for the same things. What gives the keyboard to one, or hangs a list
//! on a key, says in which pane: without it the leftmost has it. The app's sources are read.

use std::fs;
use std::path::Path;

use crate::wake_keys::sources;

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
        5,
        "the search of the list of threads is there once, and so is the button beside it that \
         filters by project: no pane has one",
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
    (
        "app/ssh.rs",
        4,
        "the form that adds a machine is a page of its own, and what holds the rest of an answer \
         lies over the window: each is there once",
    ),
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
        "actions.rs",
        1,
        "the form of an action on the settings page, which is in no pane",
    ),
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
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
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
