//! The project's actions on its settings page: each with its shortcut, the form of one, and the
//! scripts of its `t3.json` that can be imported (`ProjectActionsSettings`).

use rune::{El, Tx, col, row, text};
use talia_native_client::places::actions::visible;
use talia_native_client::shell::ProjectAction;
use talia_native_parts::badge::{Badge, Tone};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::keys::Keys;

use super::inherited;
use crate::actions::{NAME, form, icon_of, offers, pinned, sign, small};
use crate::app::action_copies::KEY;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::palette_view::keys_of;
use crate::preferences_view::listed;
use crate::settings_page::{card, heading, setting};
use crate::sign_in_view::button;

/// The web app's `max-sm`: in a window narrower than this an action does not say that it has a preview.
pub(super) const NARROW: f32 = 640.0;

pub(super) fn section(look: &Look, main: &Main, project: &str, narrow: bool) -> El {
    let busy = main.places.saving_actions;
    let offered = main.offered_actions(true);
    let import = (!offered.is_empty()).then(|| {
        button(
            look,
            "import-scripts",
            "Import scripts",
            Variant::Ghost,
            busy,
            Main::toggle_import_scripts,
        )
        .expanded(main.importing_scripts())
    });
    let head = row()
        .key("page-actions-head")
        .items_center()
        .child(col().grow(1.0).child(heading(look, "Actions")))
        .children(import);
    let importing = (main.importing_scripts() && !offered.is_empty()).then(|| {
        let about = col()
            .px(10.0)
            .py(6.0)
            .gap(3.0)
            .child(text("Import from t3.json").font(TITLE).color(look.text))
            .child(
                text("Add actions declared by this checkout without editing them first.")
                    .font(SMALL.lh(18.0))
                    .color(look.muted)
                    .wrap(),
            );
        let scripts = col()
            .key("page-offers")
            .px(6.0)
            .py(4.0)
            .children(offers(look, main, &offered, true));
        col()
            .key("page-import")
            .child(card(look, vec![about, scripts]))
    });

    let own = main.actions_of(true);
    let mut rows: Vec<El> = own
        .iter()
        .enumerate()
        .map(|(index, action)| one(look, main, index, action, (busy, narrow)))
        .collect();
    if rows.is_empty() {
        rows.push(
            row()
                .key("no-page-actions")
                .px(16.0)
                .py(10.0)
                .child(text("No actions configured.").font(SMALL).color(look.muted)),
        );
    }
    let add = Button::new("Add")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(busy)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.new_page_action();
                to_form(tx);
            }
        })
        .key("add-page-action")
        .label("Add action");
    let reset = inherited(look, main, project, KEY, "actions");
    let mut about = "Runs in this checkout or its worktree, with an optional shortcut.".to_owned();
    // A press of the arrow asks nothing more.
    if let Some(goes) = main.action_goes("Reset", false, false, &[])
        && reset.is_some()
    {
        about = format!("{about} {goes}");
    }
    let differ = main.actions_differ_on();
    if !differ.is_empty() {
        let said = format!(
            "The actions on {} are not these. A change of one here leaves them as they are. They \
             can be replaced with these; you see both and are asked first.",
            listed(&differ)
        );
        let same = Button::new("Replace them…")
            .variant(Variant::Secondary)
            .disabled(busy || !main.can_give_actions())
            .build(look.paint())
            .key("same-actions-open")
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.ask_same_actions();
                }
            });
        let row = setting(look, "Different actions", &said, None, vec![same]);
        rows.push(row.key("page-actions-differ"));
    }
    let adding = setting(look, "Add action", &about, reset, vec![add]);
    rows.push(adding.key("page-add-action"));
    if main.t3_file_invalid() {
        let said = setting(
            look,
            "t3.json is invalid",
            "A t3.json exists in this checkout but fails to parse, so every action and icon it \
             declares is ignored. Check the JSON syntax and icon values.",
            None,
            Vec::new(),
        );
        rows.push(said.key("page-actions-invalid"));
    }
    if let Some(typed) = main.page_form() {
        let typed = form(look, main, typed);
        rows.push(col().key("page-action-form").px(10.0).py(6.0).child(typed));
    }

    col()
        .key("project-actions")
        .gap(10.0)
        .child(head)
        .children(importing)
        .child(col().key("page-action-rows").child(card(look, rows)))
}

/// The form opens under all actions, where the window may end: it is shown from where it says to
/// which machines a command goes.
fn to_form(tx: &mut Tx) {
    tx.focus(NAME, true);
    tx.scroll_into_view("action-head");
}

/// One action, with when it runs by itself, its command, its shortcut and the way to its form.
fn one(
    look: &Look,
    main: &Main,
    index: usize,
    action: &ProjectAction,
    (busy, narrow): (bool, bool),
) -> El {
    let badge = |words: &str| Badge::new(words).tone(Tone::Outline).build(look.paint());
    let setup = action.raw["runOnWorktreeCreate"] == true;
    let settle = action.raw["runOnSettle"] == true;
    let title = row()
        .gap(8.0)
        .min_w(0.0)
        .items_center()
        .child(sign(look, icon_of(action.icon())))
        .child(
            text(visible(&action.name))
                .font(TITLE)
                .color(look.text)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
        .children(setup.then(|| badge("setup")))
        .children(settle.then(|| badge("on settle")))
        .children(
            action
                .preview_url()
                .filter(|_| !narrow)
                .map(|_| badge("preview · desktop only")),
        );
    let words = col().grow(1.0).min_w(0.0).gap(3.0).child(title).child(
        text(visible(&action.command))
            .font(TINY.mono())
            .color(look.muted)
            .truncate(),
    );
    let keys = keys_of(main, &format!("script.{}.run", action.id()))
        .map(|keys| Keys::new([keys]).alone().build(look.paint()));
    let edit = small(
        &format!("edit-page-action-{index}"),
        &format!("Edit {}", visible(&action.name)),
        &icons::SETTINGS,
        look,
    );
    let edit = if busy {
        edit.aria_disabled(true).opacity(0.5)
    } else {
        let (id, command) = (action.id().to_owned(), action.command.clone());
        edit.on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.edit_action_of(true, &id, &command);
                to_form(tx);
            }
        })
    };
    let both = row()
        .key(format!("page-action-{index}"))
        .px(16.0)
        .py(8.0)
        .gap(12.0)
        .items_center()
        .child(words)
        .children(keys)
        .child(edit);
    pinned(&(action.id(), &action.command), both)
}
