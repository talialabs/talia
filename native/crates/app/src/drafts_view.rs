//! The drafts at the head of the thread list (`sidebar/SidebarDraftBlock.tsx`): a row for each new
//! thread that something is written in, and the menu of such a row.

use rune::{El, PointerPress, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuEntry, MenuItem};

use crate::app::threads::drafts::DraftRow;
use crate::app::{App, Main};
use crate::look::{BODY, Look, TINY};
use crate::sidebar::{CARD, PITCH};
use crate::{composer, glance_view, icons, pane_view, sidebar};

pub const KEY: &str = "draft-menu";

/// The rows, and a line under them; none without drafts.
pub fn rows(
    look: &Look,
    main: &Main,
    drafts: &[DraftRow],
    hint: impl Fn(&str) -> Option<String>,
) -> Option<El> {
    if drafts.is_empty() {
        return None;
    }
    let line = el().key("draft-line").mt(4.0).h(1.0).fill(look.line);
    let list = col()
        .key("drafts")
        .role("list")
        .label("Drafts")
        .children(
            drafts
                .iter()
                .map(|draft| one(look, main, draft, hint(&draft.id))),
        )
        .child(line);
    Some(list)
}

fn one(look: &Look, main: &Main, draft: &DraftRow, hint: Option<String>) -> El {
    let project = { main.view.shell.projects.iter() }
        .find(|one| one.id == draft.project)
        .map_or("", |one| one.title.as_str());
    let sign = crate::project_setup_view::icon::of(look, main, &draft.project, 16.0);
    let (fill, hover) = if draft.open {
        (look.card, look.card)
    } else {
        (look.waiting.alpha(0.04), look.hover)
    };
    let head = row()
        .h(20.0)
        .w_full()
        .gap(6.0)
        .items_center()
        .child(sign)
        .child(
            text(project)
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .truncate(),
        );
    // In the corner, where a thread's card says how it is doing; "Discard draft" takes its place
    // under the pointer.
    let mark = row()
        .gap(4.0)
        .items_center()
        .child(icon(&icons::PENCIL, 12.0).color(look.waiting))
        .child(text("Draft").font(TINY).color(look.muted));
    let head = head.child(mark.group_opacity(1.0, 0.0));
    let id = draft.id.clone();
    let discard = sidebar::small(look, "draft-discard", "Discard draft")
        .w(20.0)
        .fill(look.raised)
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.discard_draft(&id);
            }
        });
    // The keys that open the row stand where "Discard draft" is, which is not offered then.
    let corner = row().absolute(0.0, 0.0).w_full().justify_end();
    let corner = match hint {
        Some(keys) => corner.child(sidebar::jump_hint(look, el().size(20.0, 20.0), &keys)),
        None => corner.group_opacity(0.0, 1.0).child(discard),
    };
    let head = el().h(20.0).child(head).child(corner);
    let (open, tab, menu) = (draft.id.clone(), draft.id.clone(), draft.id.clone());
    let card = col()
        .key("card")
        .h(CARD)
        .px(10.0)
        .py(8.0)
        .role("listitem")
        .label(format!("{}, Unsent draft, {project}", draft.preview))
        .focus_selected(draft.open)
        .hover_group()
        .radius(8.0)
        .fill(fill)
        .hover_fill(hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_row(&open);
                composer::focus(main, tx);
            }
        })
        .on_middle_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_in_tab(&tab);
                composer::focus(main, tx);
            }
        })
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_draft_row_menu(&menu, at);
            }
        })
        .child(head)
        .child(
            row().mt(4.0).h(20.0).items_center().child(
                text(draft.preview.as_str())
                    .font(BODY)
                    .color(look.title)
                    .grow(1.0)
                    .truncate(),
            ),
        )
        .child(
            row()
                .mt(2.0)
                .h(16.0)
                .gap(6.0)
                .items_center()
                .child(glance_view::machine(look, main.server_config().machine()))
                .child(
                    text(main.environment.as_str())
                        .font(TINY)
                        .color(look.muted)
                        .grow(1.0)
                        .truncate(),
                ),
        );
    let card = if draft.open {
        card.box_shadow(look.raised_shadow)
    } else {
        card
    };
    col()
        .key(format!("draft-{}", draft.id))
        .h(PITCH)
        .pt(4.0)
        .child(card)
}

/// "Copy", "Project settings" and "Discard" (`buildDraftActionMenuItems`).
pub fn menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(open) = main.draft_row_menu() else {
        return;
    };
    let (path, branch) = main.draft_places(&open.thread);
    let mut copies = Vec::new();
    for (words, key, copied) in [("Path", "path", path), ("Branch", "branch", branch)] {
        let Some(copied) = copied else { continue };
        let item = MenuItem::new(words)
            .key(format!("{KEY}-{key}"))
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                tx.copy(copied.clone());
                if let Some(main) = app.main_mut() {
                    main.close_draft_row_menu();
                    composer::focus(main, tx);
                }
            });
        copies.push(MenuEntry::item(item));
    }
    let mut menu = Menu::new(KEY)
        .label("Draft actions")
        .at(open.at.x, open.at.y)
        .open(true)
        .focus_return(pane_view::way_back(main, composer::FIELD))
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_draft_row_menu();
            }
        });
    let none = copies.is_empty();
    let copy = MenuItem::new("Copy")
        .key(format!("{KEY}-copy"))
        .aria_disabled(none)
        .submenu(copies, open.copy && !none)
        .on_submenu(|app: &mut App, open| {
            if let Some(main) = app.main_mut() {
                main.show_draft_copy(open);
            }
        });
    menu = menu.item(copy);
    let thread = open.thread.clone();
    let project = main.thread_project(&thread);
    if let Some(project) = project {
        let item = MenuItem::new("Project settings")
            .key(format!("{KEY}-project"))
            .on_select(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_draft_row_menu();
                    main.set_up_project(&project);
                }
            });
        menu = menu.item(item);
    }
    let discard = MenuItem::new("Discard")
        .key(format!("{KEY}-discard"))
        .on_select(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.discard_draft(&thread);
            }
        });
    menu.separator()
        .item(discard)
        .build_overlay(&app.look(dark).kit, layer);
}
