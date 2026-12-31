//! The button, menu and dialog of a list's saved views (the web app's `SavedViewsMenu.tsx`).
//! Each takes the page as `V`: a page puts [`button`] among its controls, [`menu`] into the same
//! tree and [`dialog`] over the window.

use rune::{Align, Color, El, Side, TextEdit, Tx, col, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::saved_views::view_name_error;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::dialog::Question;
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::At;

use crate::app::saved_views::ViewsPage;
use crate::app::{App, Main, Screen};
use crate::left::{Left as _, Opener, and_back};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::pane_view;
use crate::{icons, keys};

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
        .opens_menu(
            V::menu_open(main),
            "views-menu",
            |app, _| act(app, V::toggle_menu),
            |app| act(app, V::close_menu),
        )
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
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.faint));
    pane_view::opens(main, BUTTON, button)
}

/// The views and what is done with them, while the menu is open; with what closes it.
pub fn menu<V: ViewsPage>(look: &Look, main: &Main) -> Option<[El; 2]> {
    if !V::menu_open(main) {
        return None;
    }
    let chosen = V::saved(main).chosen(V::current(main));
    let opener = || Opener::pane(BUTTON);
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
            let row = Row::new(&view.name).icon(sign);
            row.build(look.paint())
                .key(key)
                .on_press(and_back(opener(), move |app| {
                    act(app, |main| main.apply_view::<V>(&id));
                }))
        })
        .collect();
    if !rows.is_empty() {
        rows.push(menu::separator(look.paint()).key("view-rule"));
    }
    let save = Row::new("Save current view…").icon(&icons::PLUS);
    rows.push(
        save.build(look.paint())
            .key("view-save")
            .on_press(|app: &mut App, tx: &mut Tx| {
                act(app, |main| main.name_view::<V>(false));
                tx.focus_when_shown(VIEW_NAME, true);
            }),
    );
    if let Some((_, modified)) = chosen {
        let line = |row: Row, key: &str| row.inset().build(look.paint()).key(key.to_owned());
        if modified {
            let row = line(Row::new("Update saved view"), "view-update");
            rows.push(row.on_press(and_back(opener(), |app| act(app, Main::update_view::<V>))));
        }
        rows.push(line(Row::new("Rename view…"), "view-rename").on_press(
            |app: &mut App, tx: &mut Tx| {
                act(app, |main| main.name_view::<V>(true));
                tx.focus_when_shown(VIEW_NAME, true);
            },
        ));
        let row = line(Row::new("Delete view…").destroys(), "view-delete");
        rows.push(row.on_press(and_back(opener(), |app| {
            act(app, Main::ask_delete_view::<V>)
        })));
    }
    let scrim = crate::floats::scrim(
        "views-scrim",
        pane_view::way_back(main, BUTTON),
        |app: &mut App| act(app, V::close_menu),
    );
    let at = At {
        anchor: pane_view::way_back(main, BUTTON).into(),
        side: Side::Bottom,
        align: Align::End,
    };
    let list = menu::menu::<App>(look.paint(), at, 420.0, rows)
        .key("views-menu")
        .label(V::WORDS.saved)
        .w(250.0)
        .closes_to(|app: &mut App| act(app, V::close_menu), opener());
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

/// Asks before the chosen view goes: what it narrows the list to is written down nowhere else.
pub fn question<V: ViewsPage>(look: &Look, main: &Main) -> Option<El> {
    let view = main.view_deleting::<V>()?;
    let id = view.id.clone();
    let delete = keys::act("view-delete-yes", "Delete view", move |app, _| {
        act(app, |main| main.delete_view::<V>(&id));
    });
    let title = format!("Delete view “{}”?", view.name);
    let keep = |app: &mut App| act(app, Main::keep_view::<V>);
    let no = ("view-delete-no", "Cancel");
    Some(
        Question::new("view-delete-over", "view-delete-question", title, keep, no)
            .words("Its search, filters, and sort order are lost. You can't undo this.")
            .act(delete.variant(Variant::DestructiveOutline))
            .build(look.paint()),
    )
}

/// The dialog that names a view, over the window.
pub fn dialog<V: ViewsPage>(look: &Look, main: &Main) -> Option<El> {
    let saved = V::saved(main);
    let renaming = main.view_editor::<V>()?.renaming.as_deref();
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
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::close_view_dialog::<V>))
        .key("view-cancel");
    let keep = Button::new("Save")
        .variant(Variant::Default)
        .size(Size::Micro)
        .disabled(error.is_some())
        .build(look.paint())
        .on_press(save::<V>)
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
