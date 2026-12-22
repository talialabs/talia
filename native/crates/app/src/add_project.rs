//! The dialog that adds a project, over the window: where it comes from, then a folder or an
//! address (the add-project steps of the web app's `CommandPalette.tsx`).

use rune::{Color, El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, TextInput};

use crate::app::places::{Adding, SOURCES, Step};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

const FIELD: &str = "add-input";
const WIDTH: f32 = 560.0;

pub fn overlay(look: &Look, main: &Main) -> Option<El> {
    let adding = main.places.adding.as_ref()?;
    let panel = col()
        .key("add-project")
        .role("dialog")
        .label("Add project")
        .w(WIDTH)
        .max_w_full()
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_add_project();
            }
        })
        .on_key(key)
        .child(head(look, adding))
        .child(body(look, adding))
        .children(adding.error.as_ref().map(|error| {
            row()
                .key("add-error")
                .role("alert")
                .px(16.0)
                .pb(8.0)
                .child(text(error.as_str()).font(TINY).color(look.failed).wrap())
        }))
        .child(foot(look, adding));
    Some(
        col()
            .key("add-backdrop")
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

/// The keys of the dialog, wherever in it they are typed.
fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let now = app.time();
    let Some(main) = app.main_mut() else {
        return false;
    };
    if event.key == Key::Escape {
        main.add_project_back();
        focus(main, tx);
        return true;
    }
    let taken = main.add_project_key(event, now);
    if taken {
        focus(main, tx);
    }
    taken
}

/// The field has the keys on every step that has one.
fn focus(main: &Main, tx: &mut Tx) {
    let adding = main.places.adding.as_ref();
    if adding.is_some_and(|adding| adding.step != Step::Source) {
        tx.focus(FIELD, false);
    }
}

fn head(look: &Look, adding: &Adding) -> El {
    let head = row()
        .px(10.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line);
    if adding.step == Step::Source {
        return head.child(
            row()
                .h(30.0)
                .px(6.0)
                .items_center()
                .child(text("Add project").font(SMALL_MEDIUM).color(look.text)),
        );
    }
    let back = el()
        .key("add-back")
        .role("button")
        .focusable(true)
        .label("Back")
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::BACK, 16.0).color(look.muted))
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.add_project_back();
                focus(main, tx);
            }
        });
    let (name, hint) = match adding.step {
        Step::Address => ("Git URL", "Enter Git clone URL"),
        Step::Destination(_) => ("Destination", "Enter path (e.g. ~/projects/my-app)"),
        _ => ("Folder", "Enter path (e.g. ~/projects/my-app)"),
    };
    let field = TextInput::new(&adding.input)
        .label(name)
        .placeholder(hint)
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match &mut main.places.adding {
                Some(adding) => &mut adding.input,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_key_preview(key)
        .on_input_selection(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.typed_path();
            }
        })
        .build(&look.kit)
        .key(FIELD)
        .autofocus();
    let words = adding.action();
    let go = Button::new(words)
        .variant(ButtonVariant::Contrast)
        .disabled(adding.busy || adding.input.text.trim().is_empty())
        .on_press(|app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.submit_project(now);
            }
        })
        .build(&look.kit)
        .key("add-submit");
    head.child(back)
        .child(col().grow(1.0).min_w(0.0).child(field))
        .child(go)
}

fn line(look: &Look, key: String, name: String, on: bool) -> El {
    let line = row()
        .key(key)
        .role("option")
        .focusable(true)
        .label(name)
        .a11y_selected(on)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .hover_fill(look.hover);
    if on { line.fill(look.hover) } else { line }
}

fn body(look: &Look, adding: &Adding) -> El {
    let body = col()
        .key("add-rows")
        .role("listbox")
        .label("Add project")
        .px(6.0)
        .py(6.0);
    if adding.step == Step::Source {
        let title = row()
            .h(24.0)
            .px(10.0)
            .items_center()
            .child(text("Sources").font(TINY).color(look.muted));
        let sources = SOURCES.iter().enumerate();
        let sources = sources.map(|(index, (step, key, title, said))| {
            let on = adding.highlighted() == Some(index);
            let sign = match step {
                Step::Folder => &icons::FOLDER_PLUS,
                _ => &icons::BRANCH,
            };
            let row = line(look, (*key).to_owned(), (*title).to_owned(), on)
                .py(5.0)
                .child(icon(sign, 16.0).color(look.muted))
                .child(
                    col()
                        .gap(2.0)
                        .child(text(*title).font(SMALL_MEDIUM).color(look.text))
                        .child(text(*said).font(TINY).color(look.muted)),
                )
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.choose_source(step.clone());
                        focus(main, tx);
                    }
                });
            // The dialog opens on the first.
            if index == 0 { row.autofocus() } else { row }
        });
        return body.child(title).children(sources);
    }
    let mut rows = Vec::new();
    if adding.above().is_some() {
        let up = line(look, "browse-up".into(), "Up".into(), false)
            .h(30.0)
            .child(icon(&icons::FOLDER, 15.0).color(look.muted))
            .child(text("..").font(SMALL).color(look.text))
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.leave_folder();
                    focus(main, tx);
                }
            });
        rows.push(up);
    }
    let folders = adding.folders();
    let none = folders.is_empty();
    for (index, folder) in folders.into_iter().enumerate() {
        let on = adding.highlighted() == Some(index);
        let name = folder.name.clone();
        let row = line(
            look,
            format!("browse:{}", folder.path),
            folder.name.clone(),
            on,
        )
        .h(30.0)
        .child(icon(&icons::FOLDER, 15.0).color(look.muted))
        .child(
            text(folder.name.as_str())
                .font(SMALL)
                .color(look.text)
                .truncate(),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.enter_folder(&name);
                focus(main, tx);
            }
        });
        rows.push(row);
    }
    let said = match adding.step {
        Step::Address => Some("Enter a Git clone URL and press Enter to continue."),
        Step::Destination(_) => Some("Choose a destination path and press Enter to clone."),
        _ if adding.creates() => Some("Press Enter to create this folder and add it as a project."),
        _ => None,
    };
    let said = said.filter(|_| none).map(|said| {
        row()
            .key("add-said")
            .role("status")
            .px(10.0)
            .py(8.0)
            .child(text(said).font(TINY).color(look.muted).wrap())
    });
    body.child(
        col()
            .key("add-folders")
            .max_h(320.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(rows),
    )
    .children(said)
}

fn foot(look: &Look, adding: &Adding) -> El {
    let hint = |keys: &'static str, words: &'static str| {
        row()
            .gap(5.0)
            .items_center()
            .child(
                row()
                    .px(4.0)
                    .h(16.0)
                    .items_center()
                    .radius(4.0)
                    .fill(look.code)
                    .child(text(keys).font(TINY).color(look.muted)),
            )
            .child(text(words).font(TINY).color(look.muted))
    };
    let go = match adding.step {
        Step::Source => hint("↵", "Select"),
        _ if adding.highlighted().is_some() => hint("Ctrl ↵", adding.action()),
        _ => hint("↵", adding.action()),
    };
    row()
        .px(16.0)
        .py(8.0)
        .gap(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(go)
        .child(hint("esc", "Close"))
}
