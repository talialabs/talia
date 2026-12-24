//! The sidebar's short list of threads, as the `refurnish` fork of the web app draws it
//! (`Sidebar.tsx`, `sidebar/SidebarThreadRow.tsx`, `SidebarListMarkers.tsx`,
//! `SidebarThreadGroup.tsx`, `SidebarDraftBlock.tsx`): sections under headings in one scroller, and
//! rows of two lines. Every size is in [`values`], which a script reads out of its sources. The
//! colours are the app's.
//!
//! A row is drawn twice in one place, at rest and as it is under the pointer: the buttons take
//! room from the title there, and a change of the pointer lays nothing out anew.

mod heading;
mod icons;
mod mark;
mod row;
mod values;

use std::sync::Arc;

use rune::{El, GrowthSpec, ScrollSpec, col, el, icon, text};
use talia_native_client::tidy as tidy_rules;
use talia_native_parts::list;

use crate::app::one_list::RowHints;
use crate::app::short_list::{Line, Short, is_slim};
use crate::app::{App, Main};
use crate::look::{BODY, Look};
use crate::{broadcast_view, icons as signs, thread_groups_view};
use values::{BETWEEN, HEADING, LIST_INSET, MORE, MORE_ICON, ROW, SLIM};

/// The scroller with the whole list, for the room between the search field and the foot.
pub(crate) fn view(app: &App, main: &Main, hints: &RowHints, dark: bool) -> El {
    let short = Arc::new(app.short_list(main));
    let low = short.low;
    let end = short.lines.len();
    (app.list_scrolled)
        .heard(crate::sidebar::LIST_TOP, col().key("thread-list"))
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .key("short-list")
                .min_h_frac(1.0)
                .padding(LIST_INSET)
                .child(el().key(crate::sidebar::LIST_TOP).h(0.0))
                .child(lines("short-threads", &short, 0..low, hints, dark))
                // Only spare room pushes what rests down.
                .child(el().grow(1.0))
                .child(lines("short-shelves", &short, low..end, hints, dark)),
        )
}

fn lines(
    key: &str,
    short: &Arc<Short>,
    range: std::ops::Range<usize>,
    hints: &RowHints,
    dark: bool,
) -> El {
    let start = range.start;
    let (keyed, measured, drawn) = (Arc::clone(short), Arc::clone(short), Arc::clone(short));
    let hints = hints.clone();
    col()
        .key(key)
        .role("list")
        .growth(GrowthSpec::default())
        .scroll_anchor_off_top()
        .virtual_rows(
            range.len(),
            ROW + BETWEEN,
            move |app: &App, at| line_key(app, &keyed, start + at).into(),
            broadcast_view::rows(move |app: &App, at| {
                let Some(line) = drawn.lines.get(start + at) else {
                    return el();
                };
                let Some(main) = app.main() else {
                    return el();
                };
                let look = app.look(dark);
                let body = one(app, look, main, &drawn, line, &hints);
                list::row(col().h(height(&drawn, line)).child(body))
            }),
        )
        .virtual_row_estimates(move |_: &App, at| {
            let line = measured.lines.get(start + at);
            line.map(|line| height(&measured, line))
        })
}

/// A line's height, with the room to the next one.
fn height(short: &Short, line: &Line) -> f32 {
    match line {
        Line::Section { .. } | Line::Group { .. } => HEADING + BETWEEN,
        Line::Thread { at, kind, .. } if is_slim(*kind) => {
            let grouped = (short.threads.get(*at)).is_some_and(|it| it.group.is_some());
            if grouped {
                crate::folders_view::OUTLINE
            } else {
                SLIM + BETWEEN
            }
        }
        Line::Thread { .. } | Line::Draft(_) => ROW + BETWEEN,
        Line::Room => values::AFTER_PINNED,
        Line::More(_) => MORE + BETWEEN,
    }
}

fn line_key(app: &App, short: &Short, at: usize) -> String {
    match short.lines.get(at) {
        Some(Line::Section { kind, .. }) => heading::key(*kind),
        Some(Line::Group { head, .. }) => thread_groups_view::key(head.part, &head.group.id),
        Some(Line::Thread { at, .. }) => {
            let known = short.threads.get(*at).zip(app.main());
            let key = known.map(|(it, main)| main.row_key(&it.server, &it.row.id, &it.key));
            key.unwrap_or_default()
        }
        Some(Line::Draft(at)) => {
            let draft = short.drafts.get(*at);
            draft.map_or_else(String::new, |(_, draft)| format!("draft-{}", draft.id))
        }
        Some(Line::Room) => "room".to_owned(),
        Some(Line::More(_)) => "settled-more".to_owned(),
        None => String::new(),
    }
}

fn one(app: &App, look: &Look, main: &Main, short: &Short, line: &Line, hints: &RowHints) -> El {
    match line {
        Line::Section {
            kind,
            count,
            open,
            fixed,
        } => heading::section(look, *kind, *count, *open, *fixed),
        Line::Group { head, alone } => heading::group(app, look, head, *alone, &short.threads),
        Line::Thread { at, kind, inset } => { short.threads.get(*at) }
            .and_then(|it| row::thread(app, look, main, it, *kind, *inset, hints))
            .unwrap_or_else(el),
        Line::Draft(at) => { short.drafts.get(*at) }
            .and_then(|(server, draft)| row::draft(app, look, main, server, draft, hints))
            .unwrap_or_else(el),
        Line::Room => el(),
        Line::More(hidden) => more(look, *hidden),
    }
}

/// The rest of the settled ones, some at a time.
fn more(look: &Look, hidden: usize) -> El {
    let words = format!("Show {} more", hidden.min(tidy_rules::SETTLED_MORE));
    rune::row()
        .key("settled-more")
        .h(MORE)
        .px(values::SLIM_IN)
        .gap(values::SLIM_GAP)
        .items_center()
        .radius(CORNER)
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(words.clone())
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_more_settled();
            }
        })
        .child(icon(&signs::CHEVRON_DOWN, MORE_ICON).color(look.muted))
        .child(text(words).font(BODY).color(look.muted))
}

/// The corner of everything that lies in the list.
const CORNER: f32 = values::CORNER - values::CORNER_LESS;
