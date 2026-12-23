//! The button, menu and dialog of a list's saved views (the web app's `SavedViewsMenu.tsx`).
//! Each takes the page as `V`: a page puts [`button`] among its controls, [`menu`] into the same
//! tree and [`dialog`] over the window.

use rune::{
    Color, El, Icon, Key, KeyEvent, ScrollSpec, Side, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, TextInput};
use talia_native_client::saved_views::view_name_error;

use crate::app::saved_views::ViewsPage;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::pane_view;

/// The key of the button, under which the menu hangs.
const BUTTON: &str = "saved-views";
/// The key of the field of a view's name.
pub const VIEW_NAME: &str = "view-name";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// The chosen view's name, with "*" when the list has changed since.
pub fn button<V: ViewsPage>(look: &Look, main: &Main) -> El {
    let chosen = V::saved(main).chosen(V::current(main));
    let name = chosen.map_or("Views", |(view, _)| &view.name);
    let modified = chosen.is_some_and(|(_, modified)| modified);
    let words = if modified {
        format!("{name} *")
    } else {
        name.to_owned()
    };
    let label = match modified {
        true => format!("{}: {name}, modified view", V::WORDS.saved),
        false => format!("{}: {name}", V::WORDS.saved),
    };
    let button = row()
        .key(BUTTON)
        .role("button")
        .focusable(true)
        .label(label)
        .expanded(V::menu_open(main))
        .h(32.0)
        .max_w(220.0)
        .px(10.0)
        .gap(7.0)
        .radius(8.0)
        .items_center()
        .fill(look.raised)
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .child(icon(&icons::BOOKMARK, 14.0).color(look.muted))
        .child(
            text(words)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate()
                .min_w(0.0),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.faint))
        .on_press(|app: &mut App| act(app, V::toggle_menu));
    pane_view::opens(main, BUTTON, button)
}

fn line(look: &Look, key: String, sign: Option<&'static Icon>, words: &str, color: Color) -> El {
    row()
        .key(key)
        .role("menuitem")
        .focusable(true)
        .label(words.to_owned())
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(
            el().w(14.0)
                .children(sign.map(|sign| icon(sign, 14.0).color(color))),
        )
        .child(
            text(words.to_owned())
                .font(SMALL)
                .color(color)
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
}

/// The views and what is done with them, while the menu is open; with what closes it.
pub fn menu<V: ViewsPage>(look: &Look, main: &Main) -> Option<[El; 2]> {
    if !V::menu_open(main) {
        return None;
    }
    let chosen = V::saved(main).chosen(V::current(main));
    let mut rows: Vec<El> = { V::saved(main).list().iter() }
        .map(|view| {
            let as_saved = chosen.is_some_and(|(one, modified)| one.id == view.id && !modified);
            let sign = if as_saved {
                &icons::CHECK
            } else {
                &icons::BOOKMARK
            };
            let id = view.id.clone();
            let key = format!("view:{}", view.name);
            line(look, key, Some(sign), &view.name, look.text)
                .on_press(move |app: &mut App| act(app, |main| main.apply_view::<V>(&id)))
        })
        .collect();
    if !rows.is_empty() {
        rows.push(el().key("view-rule").h(1.0).w_full().fill(look.line));
    }
    let save = line(
        look,
        "view-save".to_owned(),
        Some(&icons::PLUS),
        "Save current view…",
        look.text,
    );
    rows.push(save.on_press(|app: &mut App, tx: &mut Tx| {
        act(app, |main| main.name_view::<V>(false));
        tx.focus_when_shown(VIEW_NAME, true);
    }));
    if let Some((_, modified)) = chosen {
        if modified {
            let key = "view-update".to_owned();
            rows.push(
                line(look, key, None, "Update saved view", look.text)
                    .on_press(|app: &mut App| act(app, Main::update_view::<V>)),
            );
        }
        let key = "view-rename".to_owned();
        rows.push(line(look, key, None, "Rename view…", look.text).on_press(
            |app: &mut App, tx: &mut Tx| {
                act(app, |main| main.name_view::<V>(true));
                tx.focus_when_shown(VIEW_NAME, true);
            },
        ));
        let key = "view-delete".to_owned();
        rows.push(
            line(look, key, None, "Delete view", look.failed)
                .on_press(|app: &mut App| act(app, Main::delete_view::<V>)),
        );
    }
    let scrim = el()
        .key("views-scrim")
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .anchored_backdrop(pane_view::way_back(main, BUTTON))
        .on_press(|app: &mut App| act(app, V::close_menu));
    let list = col()
        .key("views-menu")
        .role("menu")
        .label(V::WORDS.saved)
        .w(250.0)
        .max_h(420.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .on_key(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            if event.key != Key::Escape {
                return false;
            }
            act(app, V::close_menu);
            true
        })
        .children(rows)
        .anchored(
            pane_view::way_back(main, BUTTON),
            Side::Bottom,
            rune::Align::End,
            4.0,
        );
    Some([scrim, list])
}

fn name_field<V: ViewsPage>(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut V::saved_mut(main).name,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn save<V: ViewsPage>(app: &mut App) {
    let now = app.time();
    act(app, |main| main.save_view::<V>(now));
}

/// The dialog that names a view, over the window.
pub fn dialog<V: ViewsPage>(look: &Look, main: &Main) -> Option<El> {
    let saved = V::saved(main);
    let renaming = saved.editor()?.renaming.as_deref();
    let title = match renaming {
        Some(_) => V::WORDS.rename,
        None => V::WORDS.save,
    };
    let name = saved.name.text.to_string();
    let error = view_name_error(&name, saved.list(), renaming);
    let field = TextInput::new(&saved.name)
        .label("View name")
        .placeholder(V::WORDS.placeholder)
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(name_field::<V>)
        .on_submit(|app: &mut App, _: &mut Tx| save::<V>(app))
        .build(&look.kit)
        .key(VIEW_NAME);
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .on_press(|app: &mut App| act(app, Main::close_view_dialog::<V>))
        .build(&look.kit)
        .key("view-cancel");
    let keep = Button::new("Save")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .disabled(error.is_some())
        .on_press(save::<V>)
        .build(&look.kit)
        .key("view-keep");
    let panel = col()
        .key("view-dialog")
        .role("dialog")
        .label(title)
        .w(420.0)
        .max_w_full()
        .px(20.0)
        .py(18.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            act(app, Main::close_view_dialog::<V>);
        })
        .child(text(title).font(TITLE).color(look.title))
        .child(
            text("Save your search, filters, and sort order on this device.")
                .font(SMALL)
                .color(look.muted)
                .wrap(),
        )
        .child(
            col()
                .gap(6.0)
                .child(text("View name").font(SMALL_MEDIUM).color(look.text))
                .child(field)
                // Nothing is said of a field that is still empty.
                .children(error.filter(|_| !name.is_empty()).map(|error| {
                    col()
                        .key("view-error")
                        .role("alert")
                        .child(text(error).font(TINY).color(look.failed).wrap())
                })),
        )
        .child(
            row()
                .key("view-buttons")
                .gap(8.0)
                .justify_end()
                .child(cancel)
                .child(keep),
        );
    Some(
        col()
            .key("view-backdrop")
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
