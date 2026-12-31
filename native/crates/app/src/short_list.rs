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
pub(crate) mod top;
mod values;

use std::sync::Arc;

use rune::{
    DragAutoScroll, El, GrowthSpec, PayloadHover, ScrollFade, ScrollSpec, Tx, col, el, icon, text,
};
use talia_native_client::shell::inbox::Kind;
use talia_native_client::thread_groups::Part;
use talia_native_client::tidy as tidy_rules;
use talia_native_parts::list::{self, Moves, Rows};

use crate::app::one_list::RowHints;
use crate::app::short_drag::Place;
use crate::app::short_list::{Line, Short, is_slim};
use crate::app::{App, Main};
use crate::look::{BODY, Look};
use crate::sidebar::ThreadDrag;
use crate::sight;
use crate::{broadcast_view, thread_groups_view};
pub(crate) use row::{lifted, verb_badge};
use values::{HEADING, LIST_INSET, MORE, MORE_ICON, SLOT_TINT, SLOT_TINT_THERE};

/// Of the heights in [`values`], those a drag goes by.
pub(crate) const BETWEEN: f32 = values::BETWEEN;
pub(crate) const ROW: f32 = values::ROW;
pub(crate) const SLIM: f32 = values::SLIM;
pub(crate) const SLOT: f32 = values::SLOT;

/// The scroller with the whole list, for the room between the search field and the foot.
///
/// `may`: a change from the list that was drawn before may be seen moving. While something of it is
/// dragged, that is what gives way to it.
pub(crate) fn view(app: &App, main: &Main, hints: &RowHints, may: bool, dark: bool) -> El {
    let short = Arc::new(app.short_drawn(main));
    let low = short.low;
    let end = short.lines.len();
    let line = |at| {
        let line = list::Line::new(line_key(&short, at), room(&short, at));
        let lifted = short.lifted.as_ref();
        line.block(u8::from(at >= low))
            .carried(lifted.is_some_and(|it| it.lines.contains(&at)))
    };
    let how = match (may, app.drags_in_short()) {
        (false, _) => Moves::Lands,
        (true, true) => Moves::GivesWay,
        (true, false) => Moves::Far,
    };
    let moves = app.rows.place((0..end).map(line), how);
    let list = app.rows.viewport(col().key("thread-list"), [LIST_INSET; 2]);
    let list = app.low_limit_room.hears_scrolling(list);
    let list = if moves {
        list.animated_changes()
    } else {
        list.instant_changes()
    };
    let rows = [app.rows.clone(), app.rows.from(low)];
    list.grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_fade(ScrollFade::feather(values::FADE))
        .scroll_drag_auto_scroll(edges())
        .child(
            takes_rows(col(), |y| Place::List(y - LIST_INSET))
                .key("short-list")
                .min_h_frac(1.0)
                .padding(LIST_INSET)
                .child(el().key(crate::sidebar::LIST_TOP).h(0.0))
                .child(lines(
                    "short-threads",
                    &short,
                    0..low,
                    &rows[0],
                    hints,
                    dark,
                ))
                // Only spare room pushes what rests down.
                .child(app.rows.room())
                .child(takes_rows(
                    lines("short-shelves", &short, low..end, &rows[1], hints, dark),
                    Place::Shelves,
                )),
        )
}

/// How near its edge the list scrolls under what is dragged, as a part of its height, and how fast
/// at most, in points a second (`SIDEBAR_AUTO_SCROLL`: 5 % and 3 every 5 ms).
const EDGE_PART: f32 = 0.05;
const EDGE: f32 = 10_000.0;
const EDGE_SPEED: f32 = 600.0;

/// The same in the cards.
pub(crate) fn edges() -> DragAutoScroll {
    DragAutoScroll::new(EDGE, EDGE_SPEED).max_zone_fraction(EDGE_PART)
}

/// A part of the list that a dragged row or heading can be let go in.
fn takes_rows(part: El, place: impl Fn(f32) -> Place + Copy + 'static) -> El {
    part.on_payload_hover(move |app: &mut App, hover: &PayloadHover, tx: &mut Tx| {
        let point = hover.point();
        app.carry_over(point.is_some(), tx);
        app.aim_in_short(point.map(|point| place(point.y)));
    })
    .on_payload_drop_as(move |app: &mut App, _: &ThreadDrag, point, _: &mut Tx| {
        app.drop_in_short(place(point.y));
    })
}

fn lines(
    key: &'static str,
    short: &Arc<Short>,
    range: std::ops::Range<usize>,
    placed: &Rows,
    hints: &RowHints,
    dark: bool,
) -> El {
    let (start, len) = (range.start, range.len());
    let (measured, drawn) = (Arc::clone(short), Arc::clone(short));
    let (keyed, rows) = (placed.clone(), placed.clone());
    let hints = hints.clone();
    let list = col()
        .key(key)
        .role("list")
        .growth(GrowthSpec::default())
        .scroll_anchor_off_top()
        .virtual_rows(
            len,
            ROW + BETWEEN,
            move |_: &App, at| keyed.key(at).into(),
            broadcast_view::rows(move |app: &App, at| {
                let Some(line) = drawn.lines.get(start + at) else {
                    return el();
                };
                let Some(main) = app.main() else {
                    return el();
                };
                let look = app.look(dark);
                let body = sight::row(app, key, at, || one(app, look, main, &drawn, line, &hints));
                let key = line_key(&drawn, start + at);
                let room = col().key(key).h(room(&drawn, start + at));
                let line = room.child(match &drawn.lifted {
                    Some(lifted) if lifted.lines.contains(&(start + at)) => {
                        body.opacity(if lifted.away { 0.5 } else { 0.0 })
                    }
                    _ => body,
                });
                // Nor do they light up under what is dragged past them.
                let line = if app.drags_in_short() {
                    line.inert()
                } else {
                    line
                };
                crate::sidebar::passed(app, &rows.of(at), rows.row(at, line))
            }),
        )
        .virtual_row_estimates(move |_: &App, at| {
            let known = start + at < measured.lines.len();
            known.then(|| room(&measured, start + at))
        });
    sight::watched(key, placed.within(len, list))
}

/// The height the line at a place has now, which is another while it is dragged elsewhere.
fn room(short: &Short, at: usize) -> f32 {
    let lifted = short.lifted.as_ref().filter(|it| it.lines.contains(&at));
    let there = lifted.and_then(|it| it.height);
    there.unwrap_or_else(|| short.lines.get(at).map_or(0.0, |line| height(short, line)))
}

/// A line's height, with the room to the next one.
pub(crate) fn height(short: &Short, line: &Line) -> f32 {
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
        Line::Slot(..) => SLOT + BETWEEN,
    }
}

pub(crate) fn line_key(short: &Short, at: usize) -> String {
    match short.lines.get(at) {
        Some(Line::Section { kind, .. }) => heading::key(*kind),
        Some(Line::Group { head, .. }) => thread_groups_view::key(head.part, &head.group.id),
        Some(Line::Thread { at, .. }) => {
            let known = short.threads.get(*at);
            known.map(|it| it.key.clone()).unwrap_or_default()
        }
        Some(Line::Draft(at)) => {
            let draft = short.drafts.get(*at);
            draft.map_or_else(String::new, |(_, draft)| format!("draft-{}", draft.id))
        }
        Some(Line::Room) => "room".to_owned(),
        Some(Line::More(_)) => "settled-more".to_owned(),
        Some(Line::Slot(kind, _)) => format!("slot-{}", heading::word(*kind)),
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
        } => {
            let lifted = short.lifted.as_ref().filter(|_| *kind == Kind::Settled);
            let settles = lifted.and_then(|it| it.settles);
            heading::section(look, *kind, *count, *open, *fixed, settles)
        }
        Line::Group { head, alone } => heading::group(app, look, head, *alone, &short.threads),
        Line::Thread { at, kind, inset } => { short.threads.get(*at) }
            .and_then(|it| row::thread(app, look, main, it, *kind, *inset, hints))
            .unwrap_or_else(el),
        Line::Draft(at) => { short.drafts.get(*at) }
            .and_then(|(server, draft)| row::draft(app, look, main, server, draft, hints))
            .unwrap_or_else(el),
        Line::Room => el(),
        Line::More(hidden) => more(look, *hidden),
        Line::Slot(kind, there) => slot(look, *kind, *there),
    }
}

/// A group's heading on the pointer, with the rows it has in the list.
fn lifted_group(app: &App, part: Part, group: &str, dark: bool) -> El {
    let Some(main) = app.main() else { return el() };
    let short = app.short_list(main);
    let look = app.look(dark);
    let own = |line: &Line| matches!(line, Line::Group { head, .. } if head.part == part && head.group.id == group);
    let mut lines = short.lines.iter().skip_while(|line| !own(line));
    let Some(heading @ Line::Group { head, .. }) = lines.next() else {
        return el();
    };
    let rows =
        lines.take_while(|line| matches!(line, Line::Thread { at, .. } if head.rows.contains(at)));
    let hints = RowHints::default();
    let drawn = std::iter::once(heading).chain(rows).map(|line| {
        let body = one(app, look, main, &short, line, &hints);
        col().h(height(&short, line)).child(body)
    });
    col()
        .key("lifted")
        .w_full()
        .radius(CORNER)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
        .children(drawn)
}

/// The box of a section that has nothing, while a row is dragged (`SidebarSectionPlaceholder`).
fn slot(look: &Look, kind: Kind, there: bool) -> El {
    let (tint, ink) = if there {
        (SLOT_TINT_THERE, look.title)
    } else {
        (SLOT_TINT, look.muted)
    };
    let words = text(heading::word(kind))
        .font(heading::SLOT_WORD)
        .color(ink);
    let place = rune::row().h(SLOT).center().radius(CORNER);
    col()
        .px(values::HEADING_OUT)
        .child(place.fill(look.title.alpha(tint)).child(words))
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
        .child(icon(&icons::CHEVRON_DOWN, MORE_ICON).color(look.muted))
        .child(text(words).font(BODY).color(look.muted))
}

/// The corner of everything that lies in the list.
const CORNER: f32 = values::CORNER - values::CORNER_LESS;
