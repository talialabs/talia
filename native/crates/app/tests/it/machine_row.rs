//! The details card's machine, changes and action rows, and its side chats.

use std::sync::Arc;

use rune::{Color, ElementInfo, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Action;

use crate::window::actions;
use crate::{scene, settle};

fn find(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key) && !one.exiting)
}

fn at(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    find(runtime, key).unwrap_or_else(|| panic!("no {key}"))
}

fn said(runtime: &Runtime<App>, key: &str) -> String {
    at(runtime, key).label.unwrap_or_default()
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    at(runtime, key);
    runtime.click(key);
    settle(runtime);
}

/// The colour of `words` drawn inside the element with `key`, where they are.
fn ink(runtime: &Runtime<App>, key: &str, words: &str) -> Option<Color> {
    let inside = format!("{}/", at(runtime, key).path);
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.path.starts_with(&inside) && one.text.as_deref() == Some(words));
    found.and_then(|one| one.text_color)
}

/// What was last asked to be opened in an editor.
fn opened(runtime: &Runtime<App>) -> Option<Value> {
    let all = actions(runtime).iter().rev();
    let mut all = all.filter_map(|action| match action {
        Action::Call { call, .. } if call.method == "shell.openInEditor" => {
            Some(call.payload.clone())
        }
        _ => None,
    });
    all.next()
}

#[test]
fn the_machines_row_ends_with_the_preferred_editor_and_what_lists_them() {
    let mut runtime = scene("details-editors");
    let name = at(&runtime, "environment").rect;
    let editor = at(&runtime, "environment-editor").rect;
    let chooser = at(&runtime, "environment-editors").rect;
    assert_eq!([editor[2], editor[3]], [26.0, 28.0]);
    assert_eq!([chooser[2], chooser[3]], [26.0, 28.0]);
    assert!((name[0] + name[2] - editor[0]).abs() < 0.5);
    assert!((editor[0] + editor[2] - chooser[0]).abs() < 0.5);
    assert_eq!(said(&runtime, "environment-editor"), "Open in Zed");
    assert_eq!(said(&runtime, "environment-editors"), "Choose editor");

    assert_eq!(opened(&runtime), None);
    press(&mut runtime, "environment-editor");
    assert_eq!(
        opened(&runtime).map(|one| one["editor"].clone()),
        Some(json!("zed"))
    );
    assert!(runtime.find("open-in:zed").is_none());

    press(&mut runtime, "environment-editors");
    assert!(runtime.find("open-in:zed").is_some());
    assert_eq!(at(&runtime, "environment-editors").expanded, Some(true));
    press(&mut runtime, "environment-editors");
    assert!(runtime.find("open-in:zed").is_none());
    // The name opens the list as it did.
    press(&mut runtime, "environment");
    assert!(runtime.find("open-in:zed").is_some());
}

#[test]
fn open_in_has_a_row_of_its_own_where_the_order_parts_it_from_the_machine() {
    let mut runtime = scene("details-editors");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.move_card_block("openIn", "branch");
    });
    settle(&mut runtime);
    assert!(runtime.find("environment-editor").is_none());
    assert!(runtime.find("environment-editors").is_none());
    assert_eq!(said(&runtime, "open-in"), "Open in Zed");
    press(&mut runtime, "open-in");
    assert_eq!(
        opened(&runtime).map(|one| one["editor"].clone()),
        Some(json!("zed"))
    );
    assert!(runtime.find("open-in:zed").is_none());
    press(&mut runtime, "open-in-editors");
    assert!(runtime.find("open-in:zed").is_some());
}

#[test]
fn a_project_without_an_action_offers_to_add_one() {
    let runtime = scene("details-calm");
    assert_eq!(said(&runtime, "add-first-action"), "Add action");
}

#[test]
fn changed_lines_are_coloured_and_shortened_and_read_out_exactly() {
    let mut runtime = scene("details-long");
    let exact = "vs main: 104,382 additions, 98,114 deletions";
    assert_eq!(said(&runtime, "changes"), format!("Changes {exact}"));
    assert_eq!(at(&runtime, "changes").help.as_deref(), Some(exact));
    assert_eq!(ink(&runtime, "changes", "vs main"), None);
    let added = ink(&runtime, "changes", "+104.4K").expect("the added lines");
    let removed = ink(&runtime, "changes", "-98,114").expect("the removed lines");
    assert_ne!(added, removed);

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let changes = main.view.changes.as_mut().expect("changes");
        (changes.insertions, changes.deletions) = (0, 0);
    });
    settle(&mut runtime);
    let none = ink(&runtime, "changes", "+0").expect("no added lines");
    assert_eq!(ink(&runtime, "changes", "-0"), Some(none));
    assert!(none != added && none != removed);
}

#[test]
fn side_chats_fold_as_the_other_sections_do() {
    let mut runtime = scene("details-calm");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let current = main.thread_id().expect("a thread").to_owned();
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        let mut aside = shell.threads.first().expect("a row").clone();
        let row = Arc::make_mut(&mut aside);
        row.id = "aside".into();
        row.title = "An aside".into();
        row.kin.side_chat = true;
        row.kin.parent = Some(current);
        shell.threads.push(aside);
        view.shell = shell.into();
        main.show(view, tx);
    });
    settle(&mut runtime);
    assert!(runtime.find("side-aside").is_some());
    let heading = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let found = all.find(|one| {
            one.key.as_deref() == Some("section-heading")
                && one
                    .label
                    .as_deref()
                    .is_some_and(|label| label.starts_with("Side chats"))
        });
        found.expect("the heading of the side chats")
    };
    assert_eq!(heading(&runtime).expanded, Some(true));
    let [x, y, width, height] = heading(&runtime).rect;
    runtime.pointer_down(x + width / 2.0, y + height / 2.0);
    runtime.pointer_up(x + width / 2.0, y + height / 2.0);
    settle(&mut runtime);
    assert_eq!(heading(&runtime).expanded, Some(false));
    assert!(runtime.find("side-aside").is_none());
}
