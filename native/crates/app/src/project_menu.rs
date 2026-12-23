//! The sidebar's menu of projects, and the dialog of one: its name and its removal (the web app's
//! `SidebarProjectScopeMenu` and `ProjectSettingsPanel`).

use rune::{Align, Color, El, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, TextInput};

use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::sidebar::badge;

/// The key of the sidebar's button the menu hangs from.
pub const BUTTON: &str = "project-list";

pub fn menu(look: &Look, main: &Main) -> Option<El> {
    if !main.places.menu {
        return None;
    }
    let projects = main.view.shell.projects.iter().map(|project| {
        let id = project.id.clone();
        entry(look, format!("manage:{id}"), &project.title)
            .child(badge(look, &project.title))
            .child(
                text(project.title.as_str())
                    .font(SMALL)
                    .color(look.text)
                    .truncate(),
            )
            .child(el().grow(1.0))
            .child(icon(&icons::SETTINGS, 14.0).color(look.muted))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.edit_project(&id);
                }
            })
    });
    let add = entry(look, "add-project".to_owned(), "Add project")
        .child(icon(&icons::FOLDER_PLUS, 16.0).color(look.muted))
        .child(text("Add project").font(SMALL).color(look.text))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_projects();
                main.open_add_project();
            }
        });
    let none = main.view.shell.projects.is_empty();
    let list = (!none).then(|| {
        col()
            .key("project-list-rows")
            .max_h(320.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(projects)
    });
    let line = (!none).then(|| el().h(1.0).my(4.0).fill(look.line));
    let menu = col()
        .key("project-list-menu")
        .role("menu")
        .label("Projects")
        .anchored_fit(BUTTON, Side::Bottom, Align::Start, 4.0)
        .w(264.0)
        .px(4.0)
        .py(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hit()
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_projects();
            }
        })
        .children(list)
        .children(line)
        .child(add);
    Some(menu)
}

fn entry(look: &Look, key: String, name: &str) -> El {
    row()
        .key(key)
        .role("menuitem")
        .focusable(true)
        .label(name)
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
}

pub fn dialog(look: &Look, main: &Main) -> Option<El> {
    let (editing, project) = main.edited()?;
    let body = match &editing.removing {
        Some(removal) => question(look, &removal.question, editing.busy),
        None => settings(look, main)?,
    };
    let panel = col()
        .key("project-dialog")
        .role("dialog")
        .label("Project settings")
        .w(520.0)
        .max_w_full()
        .px(20.0)
        .py(18.0)
        .gap(14.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_project();
            }
        })
        .on_key(key)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(badge(look, &project.title))
                .child(
                    text(project.title.as_str())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                ),
        )
        .child(body)
        .children(editing.error.as_ref().map(|error| {
            row()
                .key("project-error")
                .role("alert")
                .child(text(error.as_str()).font(TINY).color(look.failed).wrap())
        }));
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
        main.escape_project();
    }
    true
}

/// The name, where it is, and the way to remove it.
fn settings(look: &Look, main: &Main) -> Option<El> {
    let (editing, project) = main.edited()?;
    let field = TextInput::new(&editing.name)
        .label("Project name")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match &mut main.places.editing {
                Some(editing) => &mut editing.name,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_key_preview(key)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_project_name();
            }
        })
        .build(&look.kit)
        .key("project-name")
        .autofocus();
    let name = col()
        .gap(6.0)
        .child(text("Name").font(SMALL_MEDIUM).color(look.text))
        .child(field)
        .child(
            text(project.workspace_root.as_str())
                .font(TINY.mono())
                .color(look.muted)
                .truncate(),
        );
    let remove = Button::new("Remove project")
        .variant(ButtonVariant::Danger)
        .on_press(|app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.ask_removal(now);
            }
        })
        .build(&look.kit)
        .key("remove-project");
    let danger = row()
        .pt(14.0)
        .gap(12.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(
            col().grow(1.0).min_w(0.0).child(
                text("Removes the project and deletes its threads. Files on disk stay.")
                    .font(TINY)
                    .color(look.muted)
                    .wrap(),
            ),
        )
        .child(remove);
    Some(col().gap(16.0).child(name).child(danger))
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
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.hide_project();
                }
            })
            .build(&look.kit)
            .key("hide-project")
    } else {
        Button::new("Cancel")
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.keep_project();
                }
            })
            .build(&look.kit)
            .key("keep-project")
            .autofocus()
    };
    let words = if busy {
        "Removing…"
    } else {
        "Remove project"
    };
    let confirm = Button::new(words)
        .variant(ButtonVariant::Danger)
        .disabled(busy)
        .on_press(|app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.remove_project(now);
            }
        })
        .build(&look.kit)
        .key("confirm-remove");
    // On the left: the button that asked was on the right, and a double click must not answer what
    // it asked.
    col()
        .key("project-question")
        .gap(6.0)
        .children(said)
        .child(row().pt(10.0).gap(8.0).child(cancel).child(confirm))
}
