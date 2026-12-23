//! The drafts at the head of the thread list (`sidebar/SidebarDraftBlock.tsx`): a row for each new
//! thread that something is written in, and the menu of such a row.

use rune::{El, PointerPress, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuEntry, MenuItem};

use crate::app::threads::drafts::DraftRow;
use crate::app::{App, Main};
use crate::look::{BODY, Look, TINY};
use crate::row_layout_view::{self, Pieces};
use crate::sidebar::{CARD, CARD_TOP, PITCH};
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
                .filter_map(|draft| one(look, main, draft, hint(&draft.id))),
        )
        .child(line);
    Some(list)
}

fn one(look: &Look, main: &Main, draft: &DraftRow, hint: Option<String>) -> Option<El> {
    let thread = main.draft_thread(&draft.id)?;
    let project = thread.project.as_str();
    let layout = main.row_layout();
    let (fill, hover) = if draft.open {
        (look.card, look.card)
    } else {
        (look.waiting.alpha(0.04), look.hover)
    };
    let title = text(draft.preview.as_str()).font(BODY).color(look.title);
    let title = if layout.title_wraps() {
        title.wrap().max_lines(2)
    } else {
        title.truncate()
    };
    // Where a thread's card says how long ago it was active; in the corner "Discard draft" takes
    // its place under the pointer.
    let mark = row()
        .gap(4.0)
        .items_center()
        .child(icon(&icons::PENCIL, 12.0).color(look.waiting))
        .child(text("Draft").font(TINY).color(look.muted));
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
    let buttons = row().absolute(0.0, 0.0).w_full().h(20.0).justify_end();
    let buttons = match &hint {
        Some(keys) => buttons.child(sidebar::jump_hint(look, el().size(20.0, 20.0), keys)),
        None => buttons.group_opacity(0.0, 1.0).child(discard),
    };
    let hinted = hint.is_some();
    let cornered = move |mark: El| {
        if hinted {
            mark.opacity(0.0)
        } else {
            mark.group_opacity(1.0, 0.0)
        }
    };
    let pieces = Pieces {
        thread,
        environment: &main.environment,
        machine: glance_view::machine(look, main.server_config().machine()),
        project_icon: crate::project_setup_view::icon::of(look, main, &draft.project, 16.0),
        title,
        pen: None,
        pin: None,
        status: mark,
        terminal: None,
        subagents: None,
        pull: None,
        issues: None,
        agent: el(),
        buttons: Some(buttons),
    };
    let (lines, height) = row_layout_view::draft_card(look, &layout, pieces, cornered);
    let (open, tab, menu) = (draft.id.clone(), draft.id.clone(), draft.id.clone());
    let card = col()
        .key("card")
        .min_h(height)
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
        .child(lines);
    let card = if draft.open {
        card.box_shadow(look.raised_shadow)
    } else {
        card
    };
    let place = col()
        .key(format!("draft-{}", draft.id))
        .pt(CARD_TOP)
        .pb(PITCH - CARD - CARD_TOP)
        .child(card);
    Some(place)
}

/// "Copy", "Project settings" and "Discard draft" (`buildDraftActionMenuItems`).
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
    let discard = MenuItem::new("Discard draft")
        .key(format!("{KEY}-discard"))
        .icon(&icons::TRASH)
        .danger(true)
        .on_select(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.discard_draft(&thread);
            }
        });
    menu.separator()
        .item(discard)
        .build_overlay(&app.look(dark).kit, layer);
}
