//! Made-up states of a pull request's markdown fields with their list open, for pictures and
//! tests.

use serde_json::{Value, json};
use talia_native_client::dictation::Heard;
use talia_native_client::tabs::Direction;

use crate::app::comment_help::Field;
use crate::app::pull_code::Tab;
use crate::app::thread_pulls::Which;
use crate::app::{App, Main, PaneId};
use crate::{
    dictation_scenes, issues_scenes, pull_code_scenes, pull_guide_scenes, pull_review_scenes,
    scenes,
};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-help", |app| page(app, false)),
    ("pull-mention", |app| mention(app, false)),
    ("pull-mention-dark", |app| mention(app, true)),
    ("pull-reference", |app| reference(app, false)),
    ("pull-help-lines", |app| lines(app, false)),
    ("pull-help-guide", |app| guide(app, false)),
    ("pull-help-right", |app| right_of_two(app, Tab::Summary)),
    ("pull-help-right-lines", |app| right_of_two(app, Tab::Code)),
    ("pull-help-right-guide", |app| right_of_two(app, Tab::Guide)),
    ("pull-dictation", |app| dictation(app, false)),
];

/// A pull request on a host that completes logins and references.
#[must_use]
pub fn detail() -> Value {
    let mut detail = pull_review_scenes::edit_detail();
    detail["capabilities"]["mentions"] = true.into();
    detail["capabilities"]["referenceSigils"] = json!(["#", "!"]);
    detail
}

/// What the host answers after `@` and after `#`.
#[must_use]
pub fn options() -> Value {
    json!({"labels": [], "truncated": false,
    "authors": [
        {"login": "mira", "name": "Mira Holm", "avatarUrl": null},
        {"login": "milo", "name": null, "avatarUrl": null},
        {"login": "oskar", "name": "Oskar Vinter", "avatarUrl": null},
    ],
    "references": [
        {"reference": "#12", "kind": "issue", "number": 12,
            "title": "The lamp stays dark after a power cut", "state": "open"},
        {"reference": "#41", "kind": "change-request", "number": 41,
            "title": "Write the state on every change", "state": "merged"},
        {"reference": "#9", "kind": "issue", "number": 9,
            "title": "A log for the keeper", "state": "closed"},
    ]})
}

/// A comment on the page while it is dictated.
fn dictation(app: &mut App, dark: bool) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    dictation_scenes::able(main, dictation_scenes::microphone());
    main.press_field_dictation(Field::Draft);
    let heard = Heard::Partial {
        committed: "Once more after ".to_owned(),
        tentative: "the storm".to_owned(),
    };
    dictation_scenes::told(main, heard);
}

/// The page with its fields, none of them focused.
pub fn page(app: &mut App, dark: bool) {
    pull_review_scenes::open(app, dark, &detail());
}

/// Two servers side by side, each with the same page: "Desk" with the keyboard, on the left.
pub fn on_two_servers(app: &mut App, lines_of_code: bool) {
    let scene = |app: &mut App| {
        if lines_of_code {
            lines(app, false);
        } else {
            page(app, false);
        }
    };
    crate::beside_scenes::both(app, scene, |_| {});
}

/// Puts words into a field as if they had been typed there.
pub fn type_into(main: &mut Main, field: Field, words: &str) {
    main.help_focus(field, true, scenes::NOW);
    if let Some(edit) = main.help_edit_mut(field) {
        edit.insert(words);
    }
    main.help_typed(field, scenes::NOW);
}

fn typed(app: &mut App, words: &str) {
    let Some(main) = app.main_mut() else { return };
    type_into(main, Field::Draft, words);
    issues_scenes::answer(main, "pullRequests.filterOptions", Ok(options()));
}

/// The Code tab with a comment being written on a line.
pub fn lines(app: &mut App, dark: bool) {
    pull_code_scenes::commentable_as(app, dark, &lines_detail());
    if let Some(main) = app.main_mut() {
        pull_code_scenes::comment_on(main, 4, 5, "");
    }
}

/// The detail of the diff's lines, on a host that completes.
fn lines_detail() -> Value {
    let mut detail = pull_code_scenes::lines_detail();
    detail["capabilities"]["mentions"] = true.into();
    detail["capabilities"]["referenceSigils"] = json!(["#", "!"]);
    detail
}

/// The Guide tab, where a comment is begun by choosing lines.
fn guide(app: &mut App, dark: bool) {
    pull_guide_scenes::open(app, dark, &lines_detail());
    if let Some(main) = app.main_mut() {
        pull_guide_scenes::read(main);
    }
}

/// The pane with the pull request's page, which in a window with panes is not the one with the
/// conversation it was opened from.
#[must_use]
pub fn page_pane(main: &Main) -> Option<PaneId> {
    let shows =
        |&pane: &PaneId| main.with_pane(pane, |main| main.pull_key().is_some()) == Some(true);
    main.panes().into_iter().find(shows)
}

/// The same pull request opened from the right one of two conversations.
fn right_of_two(app: &mut App, tab: Tab) {
    scenes::tools(app, false);
    let Some(main) = app.main_mut() else { return };
    main.open_beside("t3", Direction::Right);
    let Some(right) = main.pane_of("t3") else {
        return;
    };
    let pull = Which {
        host: "github.com".to_owned(),
        repository: "Harbour/Lighthouse".to_owned(),
        number: 44,
    };
    main.in_pane(right, |main| main.open_linked_pull(&pull));
    let Some(page) = page_pane(main) else { return };
    main.in_pane(page, |main| match tab {
        Tab::Code => {
            main.keep_preference("diffFilesCollapsed", false.into());
            scenes::answer_pull(main, &lines_detail(), &pull_code_scenes::lines_activity());
            main.choose_pull_tab(Tab::Code);
            pull_code_scenes::answer(main);
            pull_code_scenes::comment_on(main, 4, 5, "");
        }
        Tab::Guide => {
            pull_guide_scenes::enable(main);
            main.keep_preference("diffFilesCollapsed", false.into());
            scenes::answer_pull(main, &lines_detail(), &pull_code_scenes::activity());
            main.choose_pull_tab(Tab::Guide);
            pull_guide_scenes::read(main);
        }
        _ => scenes::answer_pull(main, &detail(), &pull_review_scenes::talk_activity()),
    });
}

fn mention(app: &mut App, dark: bool) {
    page(app, dark);
    typed(app, "Thanks, @m");
}

fn reference(app: &mut App, dark: bool) {
    page(app, dark);
    typed(app, "Closes #");
}
