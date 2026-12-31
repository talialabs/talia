//! The drafts at the head of the thread list (`sidebar/SidebarDraftBlock.tsx`): a row for each new
//! thread that something is written in, and the menu of such a row.

use std::sync::Arc;

use rune::{El, PointerPress, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuEntry, MenuItem};
use talia_native_client::shell::ThreadRow;
use talia_native_parts::list;

use crate::app::one_list::RowHints;
use crate::app::threads::drafts::DraftRow;
use crate::app::{App, Main};
use crate::look::{BODY, Look, TINY};
use crate::row_layout_view::{self, Pieces};
use crate::sidebar::{CARD, CARD_TOP, PITCH, Stretch};
use crate::{composer, glance_view, icons, pane_view, sidebar};

pub const KEY: &str = "draft-menu";

/// Each with the server it is written on.
pub(crate) type Drafts = Arc<[(Arc<str>, DraftRow)]>;

/// The room of the line under them.
const LINE: f32 = 5.0;

/// The rows, and a line under them; none without drafts.
pub(crate) fn rows(drafts: &Drafts, hints: &RowHints, dark: bool) -> Stretch {
    let mut names: Vec<String> = { drafts.iter() }
        .map(|(_, draft)| format!("draft-{}", draft.id))
        .collect();
    // Of one line each, as the title is but in a layout that wraps it.
    let mut heights = vec![PITCH; drafts.len()];
    if !drafts.is_empty() {
        names.push("draft-line".to_owned());
        heights.push(LINE);
    }
    let (drafts, hints) = (Arc::clone(drafts), hints.clone());
    Stretch {
        names,
        heights,
        block: 0,
        heading: false,
        draw: Box::new(move |app, at| drawn(app, drafts.get(at), &hints, dark).unwrap_or_else(el)),
    }
}

/// The row of a draft, or without one the line under the last.
fn drawn(
    app: &App,
    draft: Option<&(Arc<str>, DraftRow)>,
    hints: &RowHints,
    dark: bool,
) -> Option<El> {
    let look = app.look(dark);
    let Some((server, draft)) = draft else {
        let line = el().mt(4.0).h(1.0).fill(look.line);
        return Some(col().h(LINE).child(line));
    };
    let shown = app.main()?;
    let main = if **server == *app.shown_server() {
        shown
    } else {
        app.server_screen(server)?
    };
    let hint = hints.of(server, &draft.id);
    let mut thread = main.draft_thread(&draft.id)?.clone();
    if let Some(name) = app.project_names(shown).title(server, &draft.project) {
        name.clone_into(&mut thread.project);
    }
    Some(one(look, (shown, main), &thread, server, draft, hint))
}

/// A row, whose thread is on `main`, the screen of its server; `shown` has the window's own choices.
fn one(
    look: &Look,
    (shown, main): (&Main, &Main),
    thread: &ThreadRow,
    server: &Arc<str>,
    draft: &DraftRow,
    hint: Option<String>,
) -> El {
    let project = thread.project.as_str();
    let layout = shown.row_layout();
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
    let own = || (Arc::clone(server), draft.id.clone());
    let (of, id) = own();
    let discard = sidebar::small(look, "draft-discard", "Discard draft")
        .w(20.0)
        .fill(look.raised)
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if sidebar::line_counts(app, tx)
                && let Some(main) = app.server_mut(&of)
            {
                main.discard_draft(&id);
            }
        });
    // The keys that open the row stand where "Discard draft" is, which is not offered then.
    let buttons = row().absolute(0.0, 0.0).w_full().h(20.0).justify_end();
    let buttons = match &hint {
        Some(keys) => buttons.child(sidebar::jump_hint(look, el().size(20.0, 20.0), keys)),
        None => list::over(buttons).child(discard),
    };
    let hinted = hint.is_some();
    let cornered = move |mark: El| {
        if hinted {
            mark.opacity(0.0)
        } else {
            list::under(mark)
        }
    };
    let pieces = Pieces {
        thread,
        environment: &main.environment,
        machine: glance_view::machine(look, main.drawn_config().machine()),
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
        pointed: None,
    };
    let (lines, height) = row_layout_view::draft_card(look, &layout, pieces, cornered);
    let ((of_open, open), (of_tab, tab), (of_menu, menu)) = (own(), own(), own());
    let card = col()
        .key("card")
        .min_h(height)
        .px(10.0)
        .py(8.0)
        .role("listitem")
        .label(format!("{}, Unsent draft, {project}", draft.preview))
        .focus_selected(draft.open)
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .focus_ring(2.0, -2.0, look.kit.c.border_focus)
        .hover_group()
        .radius(8.0)
        .fill(fill)
        .hover_fill(hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if !sidebar::line_counts(app, tx) {
                return;
            }
            app.open_there(&of_open, tx, |main| main.open_row(&open));
            composer::focus_shown(app, tx);
        })
        .on_middle_press(move |app: &mut App, tx: &mut Tx| {
            app.open_row_aside(&of_tab, &tab, tx);
        })
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            app.row_menu_on(&of_menu, |main, _| main.open_draft_row_menu(&menu, at));
        })
        .child(lines);
    let card = if draft.open {
        card.box_shadow(look.raised_shadow)
    } else {
        card
    };
    col()
        .key(format!("draft-{}", draft.id))
        .pt(CARD_TOP)
        .pb(PITCH - CARD - CARD_TOP)
        .child(card)
}

/// "Copy", "Project settings" and "Discard draft" (`buildDraftActionMenuItems`).
pub fn menu(app: &App, shown: &Main, dark: bool, layer: &mut Vec<El>) {
    // The menu is on the screen of the row's server.
    let up = app.screen_with(shown, |screen| screen.draft_row_menu().is_some());
    let Some((server, main)) = up else {
        return;
    };
    let Some(open) = main.draft_row_menu() else {
        return;
    };
    let (path, branch) = main.draft_places(&open.thread);
    let mut copies = Vec::new();
    for (words, key, copied) in [("Path", "path", path), ("Branch", "branch", branch)] {
        let Some(copied) = copied else { continue };
        let of = Arc::clone(&server);
        let item = MenuItem::new(words)
            .key(format!("{KEY}-{key}"))
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                tx.copy(copied.clone());
                if let Some(main) = app.server_mut(&of) {
                    main.close_draft_row_menu();
                }
                composer::focus_shown(app, tx);
            });
        copies.push(MenuEntry::item(item));
    }
    let of = Arc::clone(&server);
    let mut menu = Menu::new(KEY)
        .label("Draft actions")
        .at(open.at.x, open.at.y)
        .open(true)
        .focus_return(pane_view::way_back(shown, composer::FIELD))
        .on_close(move |app: &mut App| {
            if let Some(main) = app.server_mut(&of) {
                main.close_draft_row_menu();
            }
        });
    let none = copies.is_empty();
    let of = Arc::clone(&server);
    let copy = MenuItem::new("Copy")
        .key(format!("{KEY}-copy"))
        .aria_disabled(none)
        .submenu(copies, open.copy && !none)
        .on_submenu(move |app: &mut App, open| {
            if let Some(main) = app.server_mut(&of) {
                main.show_draft_copy(open);
            }
        });
    menu = menu.item(copy);
    let thread = open.thread.clone();
    let project = main.thread_project(&thread);
    if let Some(project) = project {
        let of = Arc::clone(&server);
        let item = MenuItem::new("Project settings")
            .key(format!("{KEY}-project"))
            .on_select_tx(move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.server_mut(&of) {
                    main.close_draft_row_menu();
                }
                app.open_project_page_on(&of, &project);
            });
        menu = menu.item(item);
    }
    let discard = MenuItem::new("Discard draft")
        .key(format!("{KEY}-discard"))
        .icon(&icons::TRASH)
        .danger(true)
        .on_select(move |app: &mut App| {
            if let Some(main) = app.server_mut(&server) {
                main.discard_draft(&thread);
            }
        });
    menu.separator()
        .item(discard)
        .build_overlay(&app.look(dark).kit, layer);
}
