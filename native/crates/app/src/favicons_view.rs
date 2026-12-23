//! The icon of a project in its dialog, and the files it is chosen from (`ProjectSettingsPanel`,
//! `ProjectFaviconPickerDialog`).

use rune::{El, Key, KeyEvent, ScrollSpec, SurfaceFit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, TextInput};
use talia_native_client::wire::Project;

use crate::app::favicons::Picker;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::sidebar::badge_of;

fn press(app: &mut App, act: fn(&mut Main)) {
    if let Some(main) = app.main_mut() {
        act(main);
    }
}

/// "Icon": what the project shows, and how to give it another.
pub fn section(look: &Look, main: &Main, project: &Project) -> El {
    let given = project.project_icon.is_some();
    let now = match (&project.favicon_path, given) {
        (_, true) => "Chosen icon",
        (Some(path), false) => path.as_str(),
        (None, false) => "Automatic",
    };
    let saving = main.icon_is_saving();
    let choose = Button::new("Choose file…")
        .disabled(saving)
        .on_press(|app: &mut App| press(app, Main::pick_icon))
        .build(&look.kit)
        .key("choose-icon");
    let reset = (given || project.favicon_path.is_some()).then(|| {
        Button::new("Reset")
            .variant(ButtonVariant::Ghost)
            .disabled(saving)
            .on_press(|app: &mut App| press(app, |main| main.choose_icon(None)))
            .build(&look.kit)
            .key("reset-icon")
    });
    col()
        .gap(6.0)
        .child(text("Icon").font(SMALL_MEDIUM).color(look.text))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(badge_of(look, &project.id, &project.title))
                .child(
                    el().grow(1.0)
                        .min_w(0.0)
                        .key("icon-now")
                        .child(text(now).font(TINY.mono()).color(look.muted).truncate()),
                )
                .children(reset)
                .child(choose),
        )
}

fn key(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if event.key != Key::Escape {
        return false;
    }
    press(app, Main::close_icon_picker);
    true
}

/// The search for image files, in place of the dialog's fields.
pub fn picker(look: &Look, picker: &Picker) -> El {
    let field = TextInput::new(&picker.query)
        .label("Search image files")
        .placeholder("Search image files…")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match &mut main.favicons.picker {
                Some(picker) => &mut picker.query,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_change(|app: &mut App, _: &mut Tx| press(app, Main::search_icons))
        .on_key_preview(key)
        .on_submit(|app: &mut App, _: &mut Tx| {
            // Rows kept from the words before are not what Return is meant for.
            press(app, |main| {
                let first = main
                    .icon_picker()
                    .filter(|picker| !picker.is_searching())
                    .and_then(|picker| picker.entries.first().cloned());
                if let Some(path) = first {
                    main.choose_icon(Some(path));
                }
            });
        })
        .build(&look.kit)
        .key("icon-search")
        .autofocus();
    let rows = picker.entries.iter().map(|path| {
        let chosen = path.clone();
        let sign = match picker.thumbnails.get(path) {
            Some(Some(picture)) => el()
                .key(format!("thumbnail:{path}"))
                .size(32.0, 32.0)
                .radius(4.0)
                .pixels_fit(picture, SurfaceFit::Fit),
            _ => el()
                .size(32.0, 32.0)
                .center()
                .child(icon(&icons::FILE, 16.0).color(look.muted)),
        };
        let name = path.rsplit('/').next().unwrap_or(path);
        row()
            .key(format!("icon-file:{path}"))
            .role("button")
            .label(format!("Use {path}"))
            .focusable(true)
            .px(8.0)
            .py(4.0)
            .gap(10.0)
            .items_center()
            .radius(7.0)
            .hover(look.hover)
            .on_press(move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.choose_icon(Some(chosen.clone()));
                }
            })
            .child(sign)
            .child(
                col()
                    .min_w(0.0)
                    .child(text(name).font(SMALL).color(look.text).truncate())
                    .child(text(path.as_str()).font(TINY).color(look.muted).truncate()),
            )
    });
    let none = picker.entries.is_empty().then(|| {
        let words = match (
            &picker.error,
            picker.is_searching(),
            picker.query.text.trim(),
        ) {
            (Some(error), _, _) => error.as_str(),
            (None, true, "") => "Indexing project files…",
            (None, true, _) => "Searching project files…",
            (None, false, "") => "No image files found.",
            (None, false, _) => "No matching image files.",
        };
        el().key("icon-none")
            .px(8.0)
            .py(8.0)
            .child(text(words).font(SMALL).color(look.muted).wrap())
    });
    let back = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|app: &mut App| press(app, Main::close_icon_picker))
        .build(&look.kit)
        .key("cancel-icon");
    col()
        .key("icon-picker")
        .gap(10.0)
        .child(field)
        .child(
            col()
                .key("icon-files")
                .max_h(320.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(rows)
                .children(none),
        )
        .child(row().justify_end().child(back))
}
