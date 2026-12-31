//! The question before a project is removed. It is asked from the project's settings page, which
//! the sidebar's project filter opens (`find_view`).

use rune::{El, Tx};
use talia_native_parts::button::Variant;
use talia_native_parts::dialog::Question;

use crate::app::{App, Main};
use crate::keys;
use crate::look::Look;
use crate::project_setup_view::icon;

/// A path and four sentences: wider than most.
const WIDE: f32 = 520.0;

pub fn dialog(look: &Look, app: &App, main: &Main) -> Option<El> {
    let (editing, project) = main.edited()?;
    let mut lines = editing.removing.question.clone();
    // Two servers may have a project of the same name at the same path: after the path, which.
    if app.several_servers() {
        let named = main.server_config().value()["environment"]["label"].as_str();
        let label = if main.environment.is_empty() {
            named.unwrap_or("Server")
        } else {
            &main.environment
        };
        lines.insert(2, format!("Environment: {label}"));
    }
    let title = lines.remove(0);
    // What was sent cannot be called back, but the window need not wait for the answer.
    let busy = editing.busy;
    let (no, words) = if busy {
        (("hide-project", "Hide"), "Removing…")
    } else {
        (("keep-project", "Cancel"), "Remove project")
    };
    let keep = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.keep_project();
        }
    };
    let decline = move |main: &mut Main| {
        if busy {
            main.hide_project();
        } else {
            main.keep_project();
        }
    };
    let remove = |app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.remove_project();
        }
    };
    let read = |app: &App| {
        let main = app.main();
        main.is_some_and(|main| main.removal_is_read(app.time()))
    };
    let remove = keys::act_once("confirm-remove", words, read, remove)
        .variant(Variant::DestructiveOutline)
        .busy(busy);
    Some(
        Question::new("project-question", "project-dialog", title, keep, no)
            .sign(icon::of(look, main, &project.id, 16.0))
            .words(lines.join("\n"))
            .wide(WIDE)
            .declines(keys::meant_for(decline))
            .act(remove)
            .build(look.paint()),
    )
}
