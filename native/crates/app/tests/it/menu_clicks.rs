//! A row of a list that hangs on a field, pressed as a person presses it: down, a frame, up. A
//! click in one step hides a list that goes when the press takes the caret out of its field.

use rune::Runtime;
use talia_native::app::App;
use talia_native_client::Action;

use crate::window::main_of;
use crate::{FRAME, scene, settle};

/// Presses the pointer on `key`, lets the window draw and lets go.
fn person_clicks(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.elements().into_iter();
    let mut found = found.filter(|one| one.key.as_deref() == Some(key));
    let [x, y, width, height] = found.next().unwrap_or_else(|| panic!("no {key}")).rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    settle(runtime);
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn has_caret(runtime: &Runtime<App>, key: &str) -> bool {
    let elements = runtime.elements();
    let focused = elements.iter().find(|one| one.focused);
    focused.is_some_and(|one| one.path.contains(&format!("/{key}/")))
}

/// The keys of the elements that begin with `prefix`, in the order they are drawn.
fn keys(runtime: &Runtime<App>, prefix: &str) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    let keys = elements.filter_map(|one| one.key);
    let keys = keys.filter(|key| key.starts_with(prefix));
    keys.map(|key| key.to_string()).collect()
}

#[test]
fn a_row_of_the_message_fields_menus_is_chosen_by_a_click() {
    for name in ["files", "at", "commands", "skills", "references"] {
        let mut runtime = scene(name);
        person_clicks(&mut runtime, "message");
        assert!(has_caret(&runtime, "message"), "{name}: no caret");
        let rows = keys(&runtime, "suggestion:");
        let row = rows.get(1).or(rows.first());
        let row = row.unwrap_or_else(|| panic!("{name}: no rows"));
        let before = main_of(&runtime).draft.text.clone();
        person_clicks(&mut runtime, row);
        let after = main_of(&runtime).draft.text.clone();
        assert_ne!(after, before, "{name}: {row}");
        assert!(has_caret(&runtime, "message"), "{name}: the caret is gone");
    }
}

/// Opens a scene's list and puts the caret in its search field, if it is not there already.
fn listed(name: &str, field: &str) -> Runtime<App> {
    let mut runtime = scene(name);
    if !has_caret(&runtime, field) {
        person_clicks(&mut runtime, field);
    }
    assert!(has_caret(&runtime, field), "{name}: no caret in {field}");
    runtime
}

/// What a row says of itself: its name and whether it is ticked.
fn said(runtime: &Runtime<App>, key: &str) -> (String, String) {
    let elements = runtime.elements().into_iter();
    let mut found = elements.filter(|one| one.key.as_deref() == Some(key));
    let row = found.next().unwrap_or_else(|| panic!("no {key}"));
    let label = row.accessible_name.map(|label| label.to_string());
    let label = label.unwrap_or_default();
    let tree = runtime.accessibility_tree();
    let mut nodes = tree.nodes.iter();
    let node = nodes.find(|(_, node)| node.label() == Some(label.as_str()));
    let ticked = node.map(|(_, node)| format!("{:?}", node.toggled()));
    (label, ticked.unwrap_or_default())
}

#[test]
fn a_list_that_stays_open_leaves_the_caret_in_its_search() {
    for (name, field, row) in [
        ("issue-labels", "issue-pick-search", "label:harbour"),
        ("pull-labels", "pick-search", "pick-label:lamp"),
        ("pull-reviewers", "pick-search", "pick-person:user:U2"),
        ("diff-base", "diff-against-search", "remote"),
        ("issues-filter-labels", "issue-pick-search", "label:bug"),
        // A row that opens a list of its own in the same place.
        ("palette", "palette-input", "palette-1"),
        (
            "start-repositories",
            "repository-base",
            "repository:/home/keeper/code/lighthouse/apps/web",
        ),
    ] {
        let mut runtime = listed(name, field);
        let was = said(&runtime, row);
        person_clicks(&mut runtime, row);
        assert_ne!(said(&runtime, row), was, "{name}: {row} did nothing");
        assert!(has_caret(&runtime, field), "{name}: the caret is gone");
    }
}

#[test]
fn a_row_of_add_project_leaves_the_caret_in_its_field() {
    let mut runtime = listed("add-folder", "add-input");
    let before = words(&runtime);
    person_clicks(&mut runtime, "browse:/home/keeper/code/lantern");
    assert_ne!(words(&runtime), before, "the folder was not opened");
    assert!(has_caret(&runtime, "add-input"), "the caret is gone");
}

#[test]
fn a_star_and_a_provider_of_the_models_leave_the_caret_in_the_search() {
    let mut runtime = listed("model-favourites", "model-search");
    let before = main_of(&runtime).draft.text.clone();
    let saved = saves(&runtime);
    person_clicks(&mut runtime, "star:claudeAgent:claude-sonnet-5-5");
    assert_eq!(saves(&runtime), saved + 1);
    assert!(
        has_caret(&runtime, "model-search"),
        "the star took the caret"
    );
    assert_eq!(main_of(&runtime).draft.text, before);

    let mut runtime = listed("models", "model-search");
    let shown = keys(&runtime, "model:");
    person_clicks(&mut runtime, "models-tab:codex");
    assert_ne!(keys(&runtime, "model:"), shown, "the tab did nothing");
    assert!(
        has_caret(&runtime, "model-search"),
        "the tab took the caret"
    );
}

/// A row that closes its list: the click takes it, and the caret is where the web app puts it.
#[test]
fn a_row_that_closes_its_list_is_taken_by_a_click() {
    for (name, field, row, then) in [
        (
            "models",
            "model-search",
            "model:claude-sonnet-5-5",
            Some("message"),
        ),
        ("start-refs", "ref-search", "ref:main", Some("message")),
        (
            "diff-base",
            "diff-against-search",
            "diff-against-option-ref:fog-signal",
            None,
        ),
        ("issue-picker", "issue-link-search", "link:t2", None),
        ("content-search", "content-search-input", "hit-1", None),
        ("file-picker", "file-picker-input", "picker-0", None),
        (
            "projects-menu",
            "scope-search",
            "scope-option-project:p1",
            None,
        ),
    ] {
        let mut runtime = listed(name, field);
        person_clicks(&mut runtime, row);
        assert!(runtime.find(field).is_none(), "{name}: {row} did nothing");
        if let Some(then) = then {
            assert!(has_caret(&runtime, then), "{name}: no caret in {then}");
        }
    }
}

/// Each pane has that list for itself.
#[test]
fn a_language_of_a_code_block_is_taken_by_a_click() {
    let mut runtime = scene("code-language");
    let list = format!("code-language:{}", main_of(&runtime).pane_key());
    let field = format!("{list}-search");
    assert!(has_caret(&runtime, &field));
    person_clicks(&mut runtime, &format!("{list}-option-asm"));
    assert!(runtime.find(&field).is_none());
    assert!(has_caret(&runtime, "message"));
    assert!(main_of(&runtime).draft_words().contains("```asm"));
}

#[test]
fn a_row_of_a_pull_requests_field_is_put_in_by_a_click() {
    for (name, row) in [
        ("pull-mention", "comment-suggestion:@milo"),
        ("pull-reference", "comment-suggestion:#41"),
    ] {
        let mut runtime = scene(name);
        // The field stands below the window's edge.
        let (_, y, ..) = runtime.find("pull-draft").expect("the field");
        runtime.wheel(1100.0, 450.0, 450.0 - y);
        settle(&mut runtime);
        person_clicks(&mut runtime, "pull-draft");
        assert!(has_caret(&runtime, "pull-draft"), "{name}: no caret");
        let written = words(&runtime);
        person_clicks(&mut runtime, row);
        assert_ne!(words(&runtime), written, "{name}: nothing was put in");
        assert!(
            has_caret(&runtime, "pull-draft"),
            "{name}: the caret is gone"
        );
    }
}

/// What the fields of the window hold.
fn words(runtime: &Runtime<App>) -> Vec<String> {
    let tree = runtime.accessibility_tree();
    let values = tree.nodes.iter().filter_map(|(_, node)| node.value());
    values.map(str::to_owned).collect()
}

fn saves(runtime: &Runtime<App>) -> usize {
    let asks = |action: &&Action| matches!(action, Action::Call { call, .. } if call.method == "server.updateSettings");
    crate::window::actions(runtime).iter().filter(asks).count()
}

#[test]
fn a_result_of_the_sidebars_search_is_opened_by_a_click() {
    let mut runtime = listed("search", "search");
    let before = words(&runtime);
    person_clicks(&mut runtime, "found:t6");
    assert_ne!(words(&runtime), before, "the thread did not open");
}
