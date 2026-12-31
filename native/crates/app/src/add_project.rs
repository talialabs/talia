//! The dialog that adds a project, over the window: where it comes from, then a folder or an
//! address (the add-project steps of the web app's `CommandPalette.tsx`).

use std::sync::Arc;

use rune::{Color, El, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::adding::{Machine, Then};
use crate::app::places::{Adding, Step};
use crate::app::{App, Main};
use crate::icons;
use crate::keys::MOD;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

const FIELD: &str = "add-input";
const WIDTH: f32 = 560.0;

pub fn overlay(app: &App, look: &Look, main: &Main) -> Option<El> {
    let (server, main) = app.adding_screen(main)?;
    let adding = main.places.adding.as_ref()?;
    let machine = app.adding_on(&server, main);
    let panel = col()
        .key("add-dialog")
        .role("dialog")
        .label(called(&adding.step))
        .w(WIDTH)
        .max_w_full()
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            app.close_adding();
        })
        .on_key(key)
        .child(head(app, look, &server, main, adding))
        .children(
            machine.map(|machine| row().px(16.0).pt(8.0).child(self::machine(look, &machine))),
        )
        .child(match adding.step {
            Step::Machine(then) => machines(app, look, adding, then),
            _ => body(look, main, adding),
        })
        .children(adding.error.as_ref().map(|error| {
            col()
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

/// What the dialog is for.
fn called(step: &Step) -> &'static str {
    match step {
        Step::Workspace { project: true, .. } => "Change project folder",
        Step::Workspace { .. } => "Choose folder",
        _ => "Add project",
    }
}

/// The machine that a step works on.
pub(crate) fn machine(look: &Look, machine: &Machine) -> El {
    let Machine { name, connected } = machine;
    let (said, ink) = if *connected {
        (format!("On {name}"), look.text)
    } else {
        (format!("{name} is not connected"), look.waiting)
    };
    row()
        .key("add-machine")
        .role("status")
        .label(said.clone())
        .h(20.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(icon(&icons::SERVER, 14.0).color(look.muted))
        .child(
            text(said.clone())
                .font(SMALL)
                .color(ink)
                .truncate()
                .help_when_truncated(said),
        )
}

/// The keys of the dialog, wherever in it they are typed.
fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let taken = app.adding_key(event, tx);
    if taken {
        focus(app, tx);
    }
    taken
}

/// The field has the keys on every step that has one.
pub(crate) fn focus(app: &mut App, tx: &mut Tx) {
    let main = app.adding_main();
    let step = main.and_then(|main| main.places.adding.as_ref().map(|adding| &adding.step));
    if step.is_some_and(|step| !matches!(step, Step::Machine(_) | Step::Source)) {
        tx.focus(FIELD, false);
    }
}

fn head(app: &App, look: &Look, server: &Arc<str>, main: &Main, adding: &Adding) -> El {
    let head = row()
        .px(10.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line);
    let title = |words: &'static str| {
        row()
            .h(30.0)
            .px(6.0)
            .items_center()
            .child(text(words).font(SMALL_MEDIUM).color(look.text))
    };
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
            app.adding_back();
            focus(app, tx);
        });
    match adding.step {
        Step::Machine(Then::NewProject) => return head.child(title("New project")),
        Step::Source if main.places.chosen && app.several_servers() => {
            return head.child(back).child(title("Add project"));
        }
        Step::Machine(_) | Step::Source => return head.child(title("Add project")),
        _ => {}
    }
    let (name, hint) = match adding.step {
        Step::Address => ("Git URL", "Enter Git clone URL"),
        Step::Destination(_) => ("Destination", "Enter path (e.g. ~/projects/my-app)"),
        Step::Workspace { .. } => ("Folder", "Choose a workspace folder"),
        _ => ("Folder", "Enter path (e.g. ~/projects/my-app)"),
    };
    let edited = Arc::clone(server);
    let field = TextInput::new(&adding.input)
        .label(name)
        .placeholder(hint)
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(move |app: &mut App| {
            app.text_on(&edited, |main| {
                let adding = main.places.adding.as_mut()?;
                Some(&mut adding.input)
            })
        })
        .on_key_preview(key)
        .on_input_selection(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.adding_main() {
                main.typed_path();
            }
        })
        .build(&look.kit)
        .key(FIELD)
        .autofocus();
    let words = adding.action();
    let go = Button::new(words)
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(adding.busy || adding.input.text.trim().is_empty())
        .build(look.paint())
        .on_press(|app: &mut App| {
            let now = app.time();
            app.on_adding(|main| main.submit_project(now));
        })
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
        .preserve_focus_on_press(true)
        .label(name)
        .a11y_selected(on)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .hover_fill(look.hover);
    if on { line.fill(look.hover) } else { line }
}

fn rows(step: &Step) -> El {
    col()
        .key("add-rows")
        .role("listbox")
        .label(called(step))
        .px(6.0)
        .py(6.0)
}

fn group(look: &Look, words: &'static str) -> El {
    row()
        .h(24.0)
        .px(10.0)
        .items_center()
        .child(text(words).font(TINY).color(look.muted))
}

/// The machines that can get the project.
fn machines(app: &App, look: &Look, adding: &Adding, then: Then) -> El {
    let offers = app.adding_offers(then);
    if offers.is_empty() {
        let none = "No connected machine can add a project.";
        return rows(&adding.step).child(
            col()
                .key("add-said")
                .role("status")
                .px(10.0)
                .py(8.0)
                .child(text(none).font(TINY).color(look.muted).wrap()),
        );
    }
    let marked = adding.machine.as_deref();
    let list = offers.into_iter().enumerate().map(|(index, offer)| {
        let on = marked.map_or(index == 0, |marked| marked == offer.id);
        let line = line(look, format!("add-on:{}", offer.id), offer.name.clone(), on)
            .h(34.0)
            .child(icon(&icons::SERVER, 16.0).color(look.muted))
            .child(
                text(offer.name.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .truncate()
                    .help_when_truncated(offer.name),
            )
            .children(
                offer
                    .here
                    .then(|| text("Shown now").font(TINY).color(look.muted)),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                app.add_on(&offer.id, then);
                focus(app, tx);
            });
        // The dialog opens on the first.
        if index == 0 { line.autofocus() } else { line }
    });
    rows(&adding.step).child(group(look, "Machines")).child(
        col()
            .key("add-machines")
            .max_h(320.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(list),
    )
}

fn body(look: &Look, main: &Main, adding: &Adding) -> El {
    let body = rows(&adding.step);
    if adding.step == Step::Source {
        let title = group(look, "Sources");
        let sources = crate::starts_view::sources(look, main, adding.highlighted());
        return body.child(title).children(sources);
    }
    let mut rows = Vec::new();
    if adding.above().is_some() {
        let up = line(look, "browse-up".into(), "Up".into(), false)
            .h(30.0)
            .child(icon(&icons::FOLDER, 15.0).color(look.muted))
            .child(text("..").font(SMALL).color(look.text))
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.adding_main() {
                    main.leave_folder();
                }
                focus(app, tx);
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
            if let Some(main) = app.adding_main() {
                main.enter_folder(&name);
            }
            focus(app, tx);
        });
        rows.push(row);
    }
    let said = match adding.step {
        Step::Address => Some("Enter a Git clone URL and press Enter to continue."),
        Step::Destination(_) => Some("Choose a destination path and press Enter to clone."),
        Step::Folder if adding.creates() => {
            Some("Press Enter to create this folder and add it as a project.")
        }
        _ => None,
    };
    let said = said.filter(|_| none).map(|said| {
        col()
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
    let hint = |keys: String, words: &'static str| {
        row()
            .gap(5.0)
            .items_center()
            .child(
                row()
                    .px(4.0)
                    .h(16.0)
                    .items_center()
                    .radius(values::KBD)
                    .fill(look.code)
                    .child(text(keys).font(TINY).color(look.muted)),
            )
            .child(text(words).font(TINY).color(look.muted))
    };
    let go = match adding.step {
        Step::Machine(_) | Step::Source => hint("↵".to_owned(), "Select"),
        _ if adding.highlighted().is_some() => hint(format!("{MOD} ↵"), adding.action()),
        _ => hint("↵".to_owned(), adding.action()),
    };
    row()
        .px(16.0)
        .py(8.0)
        .gap(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(go)
        .child(hint("esc".to_owned(), "Close"))
}
