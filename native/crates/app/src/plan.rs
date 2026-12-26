//! A proposed plan: its card among the rows, the list of what can be done with it, and the question
//! where in the workspace to save it (the web app's `ProposedPlanCard.tsx`).

use rune::{Align, El, ScrollSpec, Side, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, TextInput};
use talia_native_client::thread::Item;
use talia_native_client::turns::plan;

use crate::app::{App, Main, Screen};
use crate::floats::Floats as _;
use crate::icons;
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::rows::{self, Shown};

/// The key of the path's field.
pub const PATH: &str = "plan-path";

/// The height of a long plan that is not opened.
const CUT: f32 = 416.0;

fn menu_key(item: &str) -> String {
    format!("plan-menu:{item}")
}

pub fn card(item: &Item, words: &str, streaming: bool, shown: &Shown) -> El {
    let look = shown.look;
    let title = plan::title(words).unwrap_or_else(|| "Proposed plan".to_owned());
    let long = plan::is_long(words);
    let finding = shown.beside.is_none()
        && (shown.links.navigate.find.as_ref()).is_some_and(|find| find.typed());
    let cut = long && !shown.open && !finding;
    let id = item.id.clone();
    let actions = el()
        .key(menu_key(&item.id))
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Plan actions")
        .fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_plan_menu(&id);
                if main.turns.plan_menu.is_some() {
                    tx.focus_when_shown("plan-copy", false);
                }
            }
        })
        .child(icon(&icons::DOTS, 16.0).color(look.text));
    let head = row()
        .gap(8.0)
        .items_center()
        .child(
            row()
                .h(20.0)
                .px(6.0)
                .radius(6.0)
                .items_center()
                .fill(look.hover)
                .child(text("Plan").font(TINY_MEDIUM).color(look.text)),
        )
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(title)
                    .role("heading")
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .truncate(),
            ),
        )
        .child(actions);
    let said = shown.aside.said.as_ref().map(|(words, failed)| {
        let ink = if *failed { look.failed } else { look.muted };
        col()
            .pt(8.0)
            .role(if *failed { "alert" } else { "status" })
            .child(text(words.as_str()).font(TINY).color(ink).wrap_anywhere())
    });
    let body = if cut {
        rows::said(look, &item.id, &plan::preview(words), false, true, shown)
    } else {
        rows::said(look, &item.id, &plan::shown(words), streaming, true, shown)
    };
    // The same depth cut or whole: what is in the text keeps its place.
    let held = col().child(body);
    let held = if cut {
        held.max_h(CUT).clip_fade_linear(0.0, 0.0, 0.0, 96.0)
    } else {
        held
    };
    let body = col().key("plan-body").pt(16.0).child(held);
    let more = long.then(|| {
        let words = if shown.open {
            "Collapse plan"
        } else {
            "Expand plan"
        };
        let id = item.id.clone();
        row().key("plan-foot").pt(16.0).justify_center().child(
            row()
                .key("plan-more")
                .h(28.0)
                .px(10.0)
                .radius(8.0)
                .items_center()
                .role("button")
                .focusable(true)
                .label(words)
                .expanded(shown.open)
                .fill(look.hover)
                .on_press(move |app: &mut App, tx: &mut Tx| rows::toggle(app, tx, &id))
                .child(text(words).font(SMALL_MEDIUM).color(look.text)),
        )
    });
    col().py(6.0).child(
        col()
            .key("plan-card")
            .role("group")
            .label("Proposed plan")
            .padding(18.0)
            .radius(14.0)
            .fill(look.card)
            .border(1.0, look.line)
            .child(head)
            .children(said)
            .child(body)
            .children(more),
    )
}

/// The list of a plan's actions and the question where to save one, over the window.
pub fn overlays(app: &App, main: &Main, dark: bool) -> Vec<El> {
    let look = app.look(dark);
    let mut over = Vec::new();
    if let Some(id) = &main.turns.plan_menu {
        over.extend(menu(look, main, app.downloads.is_some(), id));
    }
    if let Some(save) = main.plan_save() {
        let close = |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_plan_save();
            }
        };
        let field = TextInput::new(&save.path)
            .label("Workspace path")
            .placeholder(&save.name)
            .width(None)
            .disabled(save.saving)
            .on_edit(|app: &mut App| match &mut app.screen {
                Screen::Main(main) => match main.plan_save_mut() {
                    Some(save) => &mut save.path,
                    None => &mut app.nowhere,
                },
                Screen::Pairing(_) => &mut app.nowhere,
            })
            .on_submit(|app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.save_plan();
                }
            })
            .build(&look.kit)
            .key(PATH);
        let error = save.error.as_ref().map(|words| {
            col()
                .role("alert")
                .child(text(words.as_str()).font(TINY).color(look.failed).wrap())
        });
        let cancel = Button::new("Cancel")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .disabled(save.saving)
            .on_press(close)
            .build(&look.kit)
            .key("plan-cancel");
        let go = Button::new(if save.saving { "Saving..." } else { "Save" })
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Small)
            .disabled(save.saving)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.save_plan();
                }
            })
            .build(&look.kit)
            .key("plan-confirm");
        Dialog::new("plan-save", "Save plan to workspace")
            .open(true)
            .width(520.0)
            .fit()
            .body_padded(true)
            .description(format!("Enter a path relative to {}.", save.root))
            .close_disabled(save.saving)
            .child(
                col()
                    .gap(6.0)
                    .child(text("Workspace path").font(TINY_MEDIUM).color(look.text))
                    .child(field)
                    .children(error),
            )
            .footer(row().gap(8.0).justify_end().child(cancel).child(go))
            .on_close(close)
            .build(&look.kit, &mut over);
    }
    over
}

fn menu(look: &Look, main: &Main, downloads: bool, id: &str) -> Vec<El> {
    let anchor = menu_key(id);
    let scrim = crate::floats::scrim("plan-scrim", anchor.clone(), |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.turns.plan_menu = None;
        }
    });
    let entry = |key: &str, words: &str| {
        row()
            .key(key.to_owned())
            .h(28.0)
            .px(8.0)
            .radius(7.0)
            .items_center()
            .role("menuitem")
            .focusable(true)
            .label(words.to_owned())
            .hover_fill(look.hover)
            .child(text(words.to_owned()).font(SMALL).color(look.text))
    };
    let copy = entry("plan-copy", "Copy to clipboard").on_press(|app: &mut App, tx: &mut Tx| {
        let words = app.main_mut().and_then(Main::take_plan_to_copy);
        if let Some(words) = words {
            tx.copy(words);
        }
    });
    let download = downloads.then(|| {
        entry("plan-download", "Download as markdown").on_press(|app: &mut App| {
            let folder = app.downloads.clone();
            if let (Some(folder), Some(main)) = (folder, app.main_mut()) {
                main.download_plan(&folder);
            }
        })
    });
    let save = main.can_save_plan().then(|| {
        entry("plan-save-entry", "Save to workspace").on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.ask_where_to_save_plan();
                tx.focus(PATH, true);
            }
        })
    });
    let list = col()
        .key("plan-actions")
        .surface("menu")
        .focus_group()
        .label("Plan actions")
        .anchored(anchor, Side::Bottom, Align::End, 4.0)
        .w(210.0)
        .max_h(200.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .closes(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.turns.plan_menu = None;
            }
        })
        .child(copy)
        .children(download)
        .children(save);
    vec![scrim, list]
}
