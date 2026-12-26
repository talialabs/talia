//! The question before a project is removed. It is asked from the project's settings page, which
//! the sidebar's project filter opens (`find_view`).

use rune::{Color, El, Key, KeyEvent, Tx, col, row, text};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::{App, Main};
use crate::keys;
use crate::look::{Look, SMALL, SMALL_MEDIUM};
use crate::project_setup_view::icon;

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
    let body = question(look, &lines, editing.busy);
    let panel = col()
        .key("project-dialog")
        .role("dialog")
        .label("Remove project")
        .w(520.0)
        .max_w_full()
        .px(20.0)
        .py(18.0)
        .gap(14.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        // A press beside it does not answer it: the second press of a double click lands there.
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_project();
            }
        })
        .on_key(key)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(icon::of(look, main, &project.id, 16.0))
                .child(
                    text(project.title.as_str())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                ),
        )
        .child(body);
    Some(
        col()
            .key("project-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(24.0)
            .pt(96.0)
            .fill(Color::BLACK.alpha(0.2))
            .hit()
            .child(panel),
    )
}

fn key(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if event.key != Key::Escape {
        return false;
    }
    if let Some(main) = app.main_mut() {
        main.keep_project();
    }
    true
}

/// What the user is asked before a project goes.
fn question(look: &Look, lines: &[String], busy: bool) -> El {
    let said = lines.iter().enumerate().map(|(index, line)| {
        let line = text(line.as_str()).wrap();
        if index == 0 {
            line.font(SMALL_MEDIUM).color(look.text)
        } else {
            line.font(SMALL).color(look.muted)
        }
    });
    // What was sent cannot be called back, but the window need not wait for the answer.
    let cancel = if busy {
        Button::new("Hide")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.hide_project();
                }
            })
            .key("hide-project")
    } else {
        Button::new("Cancel")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.keep_project();
                }
            })
            .key("keep-project")
            .autofocus()
    };
    let words = if busy {
        "Removing…"
    } else {
        "Remove project"
    };
    let confirm = Button::new(words)
        .variant(Variant::DestructiveOutline)
        .size(Size::Xs)
        .disabled(busy)
        .build(look.paint())
        .on_press(keys::meant(|app: &mut App, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.remove_project(now);
            }
        }))
        .key("confirm-remove");
    // On the left: the button that asked was on the right, and a double click must not answer what
    // it asked.
    col()
        .key("project-question")
        .gap(6.0)
        .children(said)
        .child(row().pt(10.0).gap(8.0).child(cancel).child(confirm))
}
