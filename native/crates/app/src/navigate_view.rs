//! What lies over the conversation to get around in it: the button to its end, the overview of the
//! user's messages at its left side, and the find bar. After the web app's `TimelineOverlays.tsx`,
//! `TimelineMinimap.tsx` and `ThreadFindBar.tsx`.

use std::borrow::Cow;
use std::rc::Rc;

use rune::{
    Align, El, Key, KeyEvent, Mods, PointerEvent, ScrollAnchor, ScrollPos, Side, TextHighlight,
    Transition, Tx, WheelEvent, col, el, icon, row, text,
};
use rune_kit::markdown::Highlight;
use rune_kit::{Case, Markdown, TextInput};
use talia_native_client::navigate::{self, TARGET_OFFSET};
use talia_native_client::thread::Kind;
use talia_native_client::time::Millis;
use talia_native_client::timeline::Row;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::app::navigate::{Find, Scroll, WAKE};
use crate::app::{App, Main, PaneId};
use crate::forks_view::{SIDE_FIELD, side_timeline};
use crate::line_stays::Spot;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::rows::Shown;
use crate::{composer, group_box, icons, keys, pane_view, panel};

pub const FIELD: &str = "thread-find-field";
/// A row of which only this much still shows at the top is not the one being read.
pub const INSET: f32 = TARGET_OFFSET + 1.0;
/// The key of the shown hit's mark, for scrolling to it.
pub(crate) const HIT: &str = "thread-find-hit";
/// So much of it has to be in sight.
const HIT_HIGH: f32 = 20.0;
const BUTTON: f32 = 28.0;
const BAR_WIDTH: f32 = 340.0;
/// What stays free at each side of it in a pane that is no wider.
const BAR_ASIDE: f32 = 8.0;

/// The lines above and below the conversation, which what lies on it is placed by: an overlay
/// finds its place by one key, and every pane has a conversation.
pub const TOP: &str = "conversation-top";
pub const BOTTOM: &str = "conversation-bottom";

/// A key that no other pane has.
fn own_key(main: &Main, key: &str) -> String {
    format!("{key}:{}", main.place())
}

/// [`TOP`] or [`BOTTOM`], to be put there.
pub fn edge(main: &Main, edge: &str) -> El {
    el().key(own_key(main, edge)).w_full().h(0.0)
}

/// The side chat that something is for; none for the thread.
type Of = Option<Rc<str>>;

/// [`TOP`] of the side chat `thread`, over its conversation.
fn side_top(main: &Main, thread: &str) -> String {
    own_key(main, &format!("{TOP}-{thread}"))
}

/// The same, to be put there.
pub(crate) fn side_edge(main: &Main, thread: &str) -> El {
    el().key(side_top(main, thread)).w_full().h(0.0)
}

/// Carries out a jump that is waiting.
pub fn show(main: &mut Main, tx: &mut Tx) {
    if main.take_was_there() {
        // As in [`Main::show`] for one that comes only now. What is read in the pane beside it stays
        // where it is.
        tx.settle_keep_scroll();
        if !main.goes_somewhere() {
            tx.scroll_to_bottom_instant(main.scroll_key());
        }
    }
    show_in(main, None, tx);
}

/// The same in the side chat of this pane, if it shows one: when its find is due again.
pub(crate) fn tick_side(main: &mut Main, now: Millis, tx: &mut Tx) -> Option<Millis> {
    let side = main.side_shown().map(str::to_owned)?;
    // Shown in two panes it has one find, which goes on in the one with the keyboard.
    if main.side_goes_on_elsewhere(main.pane(), &side) {
        return None;
    }
    let due = main.find_tick_of(Some(&side), now);
    show_in(main, Some(&side), tx);
    due
}

fn show_in(main: &mut Main, side: Option<&str>, tx: &mut Tx) {
    let Some(scroll) = main.take_scroll(side) else {
        return;
    };
    // A hit that is in sight already moves nothing, and what a side chat shows goes along to another
    // pane. Where it does move, it is noted anew.
    if side.is_none() {
        main.stops_gliding();
    }
    if side.is_none() || !matches!(scroll, Scroll::Hit(_)) {
        main.lines.leave(main.pane(), scroll == Scroll::End);
    }
    let timeline = side.map_or_else(|| main.scroll_key(), |side| side_timeline(main, side));
    if let Some(side) = side
        && main.lines.stops(main.pane(), &timeline)
    {
        main.side_sees(side, None, Some(true));
    }
    match scroll {
        Scroll::End => tx.scroll_to_bottom(timeline),
        Scroll::Place(left) => {
            // With the whole way to its list: a row that is not mounted is found by no other scope.
            let row = format!("{timeline}/rows/{}", left.key);
            tx.release_stick_bottom(timeline);
            tx.scroll_to_anchor(ScrollAnchor::new(row, left.local_offset));
        }
        Scroll::Top(row) => {
            let (row, _) = place_of(main, side, &row);
            // Two servers beside each other can have rows of one name.
            let row = format!("{timeline}/rows/{row}");
            tx.release_stick_bottom(timeline);
            tx.scroll_key_to(row, TARGET_OFFSET);
        }
        Scroll::Hit(row) => {
            main.lines.look_for_hit(tx, main.pane(), &timeline);
            tx.stop_scroll(timeline.clone());
            tx.release_stick_bottom(timeline);
            let (place, in_group) = place_of(main, side, &row);
            if in_group {
                tx.scroll_into_view_in(place.clone(), row);
            }
            // By the pane: a side chat can stand in two.
            tx.scroll_center_highlight_unless_visible_in(main.pane_key(), place, HIT);
        }
    }
}

/// What is read beside a thread is drawn in this pane for the first time. Where it came from another
/// one, as by "Move to tab" and back, it is where it was read there, in the frame that first shows
/// it: with the hit of its find at the same height, or else with the same words at the top. `high` is
/// how high it is here: below the chat there can be too little room for that height.
pub(crate) fn comes_along(main: &mut Main, spot: &Spot, high: f32, tx: &mut Tx) {
    let shown = main.places_beside(&spot.thread);
    let Some(left) = main.lines.left(spot, &shown) else {
        return;
    };
    let thread = Some(&*spot.thread);
    let hit = { left.place().map(str::to_owned) }
        .and_then(|place| main.side_sight_left(&spot.thread, &place));
    let top = hit.as_ref().and_then(|(row, _)| left.hit_in(row));
    let fits = |top: f32, high: f32| top >= 0.0 && top + HIT_HIGH <= high;
    // Its row can be in sight without it, where an answer is long.
    let hit = hit.filter(|_| top.is_none_or(|top| fits(top, left.high)));
    let Some((row, away)) = hit else {
        main.lines.put_back(tx, spot, left);
        return;
    };
    let (place, in_group) = place_of(main, thread, &row);
    if in_group {
        tx.scroll_into_view_in(place.clone(), row.clone());
    }
    let timeline = spot.timeline.clone();
    let top = top.filter(|top| away && !in_group && fits(*top, high));
    if let Some(top) = top {
        tx.release_stick_bottom(timeline.clone());
        // The first draws its row, the second finds it there. By `timeline/rows/row/hit` Rune finds
        // no hit deeper in a row, as in an answer, and takes the row's top edge for it.
        tx.scroll_center_highlight_in_instant(timeline.clone(), place, HIT);
        tx.scroll_key_to(format!("{timeline}/{HIT}"), top);
    } else if away {
        tx.release_stick_bottom(timeline.clone());
        tx.scroll_center_highlight_in_instant(timeline, place, HIT);
    } else {
        // In a narrower pane the end can be without the hit.
        tx.scroll_center_highlight_unless_visible_in_instant(timeline, place, HIT);
    }
}

fn place_of(main: &Main, side: Option<&str>, row: &str) -> (String, bool) {
    group_box::place_of(main.rows_read(side), row)
}

pub(crate) fn then_show(app: &mut App, tx: &mut Tx, act: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        act(main);
        show(main, tx);
    }
}

/// The conversation's size, as laid out.
pub fn laid_out(app: &mut App, [_, _, width, height]: [f32; 4]) {
    if let Some(main) = app.main_mut() {
        main.navigate.size = (width, height);
    }
}

/// Whether the conversation shows its end. Like [`seen`], this is not heard in a pane by itself.
pub fn at_end(app: &mut App, pane: PaneId, at_end: bool) -> bool {
    in_pane(app, pane, |main| {
        (at_end || !main.glides_to_end()) && main.sees_end(at_end)
    })
}

/// The rows in sight.
pub fn seen(app: &mut App, pane: PaneId, rows: rune::VisibleRows) -> bool {
    in_pane(app, pane, |main| main.sees_rows(rows.overlapping))
}

/// The conversation of this pane has moved. Whether the way to its end comes or goes by that: a hand
/// that goes up takes it from a glide, and so does whatever else scrolls it up.
pub(crate) fn heads(
    app: &mut App,
    pane: PaneId,
    at: &ScrollPos,
    by_hand: bool,
    tx: &mut Tx,
) -> bool {
    let now = app.time();
    in_pane(app, pane, |main| {
        let timeline = main.scroll_key();
        main.lines.heads(tx, pane, &timeline, at, by_hand, now) && main.sees_end(false)
    })
}

/// Hears a wheel over the conversation `timeline` and lets it scroll ([`Lines::wheel`]).
///
/// [`Lines::wheel`]: crate::line_stays::Lines::wheel
pub(crate) fn hears_wheel(
    pane: PaneId,
    timeline: String,
) -> impl Fn(&mut App, WheelEvent, &mut Tx) -> bool {
    move |app, event, tx| {
        if let Some(main) = app.main_with_mut(pane) {
            main.lines.wheel(pane, &timeline, &event);
        }
        tx.live_only();
        false
    }
}

/// The same of a side chat. Nothing it draws goes by them.
pub(crate) fn side_at_end(app: &mut App, pane: PaneId, thread: &str, at_end: bool) -> bool {
    in_pane(app, pane, |main| {
        let glides = main.lines.glides(pane, &side_timeline(main, thread));
        main.side_sees(thread, None, Some(!at_end && !glides));
        false
    })
}

pub(crate) fn side_seen(
    app: &mut App,
    pane: PaneId,
    thread: &str,
    rows: rune::VisibleRows,
) -> bool {
    in_pane(app, pane, |main| {
        main.side_sees(thread, Some(rows.overlapping), None);
        false
    })
}

fn in_pane(app: &mut App, pane: PaneId, run: impl FnOnce(&mut Main) -> bool) -> bool {
    let main = app.main_with_mut(pane);
    let done = main.and_then(|main| main.in_pane(pane, run));
    done.unwrap_or(false)
}

/// `chat.find` in the thread, or in the side chat `side`. False when there is nothing to find in.
pub(crate) fn find_in_thread(main: &mut Main, side: Option<&str>, tx: &mut Tx) -> bool {
    let now = tx.unix_ms();
    if !main.open_find_of(side, now) {
        return false;
    }
    if let Some(due) = main.find_tick_of(side, now) {
        tx.wake_at_unix_key(WAKE, due);
    }
    tx.focus_when_shown_in(main.pane_key(), FIELD, false);
    true
}

/// `thread.previousTurn` and `thread.nextTurn`, in the thread or in the side chat `side`.
pub(crate) fn turn(main: &mut Main, side: Option<&str>, tx: &mut Tx, forward: bool) -> bool {
    let went = main.step_turn_of(side, forward);
    show_in(main, side, tx);
    went
}

/// A part of a row with the hits of the find in its words marked; `shown` is the one that is gone to.
fn mark(look: &Look, row: El, words: &str, shown: Option<u64>) -> El {
    let (soft, strong) = (look.waiting.alpha(0.22), look.waiting.alpha(0.6));
    let mut seen = 0;
    row.highlight_texts(move |text| {
        let mut marks = Vec::new();
        for range in navigate::occurrences(text, words) {
            let hot = shown == Some(seen);
            seen += 1;
            let mark = TextHighlight::new(range, if hot { strong } else { soft });
            marks.push(if hot { mark.key(HIT) } else { mark });
        }
        marks
    })
}

/// `el` with the find's words marked, for the part of a row that the find reads: a message, the
/// answers of a question card. What stands beside the thread has a find of its own, or none.
pub fn found(look: &Look, el: El, id: &str, shown: &Shown) -> El {
    let find = shown.links.find_of(shown.beside);
    let Some(words) = find.and_then(|find| find.marked()) else {
        return el;
    };
    let at = find
        .filter(|find| find.row.as_deref() == Some(id))
        .and_then(|find| find.hit.as_ref().map(|hit| hit.occurrence));
    mark(look, el, words, at)
}

/// The same for a part of an answer or a plan, which is Markdown: the walk over a row does not get
/// into it. `seen` counts the hits from the row's first part on.
pub fn marked(
    look: &Look,
    markdown: Markdown,
    source: &str,
    words: &str,
    shown: Option<u64>,
    seen: &mut u64,
) -> Markdown {
    let (soft, strong) = (look.waiting.alpha(0.22), look.waiting.alpha(0.6));
    let found = rune_kit::markdown::find(source, words, Case::Insensitive);
    markdown.highlights(found.into_iter().map(|ranges| {
        let hot = shown == Some(*seen);
        *seen += 1;
        let mark = if hot {
            Highlight::current().bg(strong).key(HIT)
        } else {
            Highlight::new().bg(soft)
        };
        (ranges, mark)
    }))
}

/// Everything that lies over the conversation. `card`: the details card covers its right edge.
pub fn overlays(app: &App, main: &Main, dark: bool, card: bool) -> Vec<El> {
    let look = app.look(dark);
    let mut over = Vec::new();
    if main.thread().is_none() || main.rows.is_empty() {
        return over;
    }
    over.extend(overview(look, main));
    if let Some(find) = &main.navigate.find {
        let room = if card { panel::COVER + 4.0 } else { 0.0 };
        // Beside the details card, and before the first frame, there is room.
        let wide = main.conversation_width().filter(|_| !card);
        let wide = wide.unwrap_or(f32::INFINITY);
        over.push(find_bar(look, main, None, find, (wide, room)));
    } else if main.navigate.away {
        // The pill over the message field has the way itself, or this stands over it.
        let pill = main.pill_face(app.now).is_some();
        if !(pill && main.pill_leads_to_end()) {
            let over_it = if pill { main.pill_room(app.now) } else { 0.0 };
            over.push(to_end(look, main, over_it));
        }
    }
    over
}

/// "Scroll to end", which says so when an approval waits there.
fn to_end(look: &Look, main: &Main, higher: f32) -> El {
    let (own, below) = main.navigate.approvals;
    let total = own + below;
    let words = match (own, total) {
        (_, 0) => "Scroll to end".to_owned(),
        (1.., 1) => "Approval waiting".to_owned(),
        (1.., _) => format!("{total} approvals waiting"),
        (0, 1) => "Subagent approval waiting".to_owned(),
        (0, _) => format!("{below} subagent approvals waiting"),
    };
    // The row of the error may be out of sight, and nothing else says it then.
    let words = match main.error_row() {
        Some(_) => format!("{words} · Provider error"),
        None => words,
    };
    let queued = main.waiting_queue(None).len();
    let button = row()
        .key("to-end")
        .role("button")
        .focusable(true)
        .label(words.clone())
        .h(28.0)
        .px(12.0)
        .gap(6.0)
        .items_center()
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hover_fill(look.hover)
        .hit()
        .anchored(
            own_key(main, BOTTOM),
            Side::Top,
            Align::Center,
            10.0 + higher,
        )
        .children((total > 0).then(|| icon(&icons::SHIELD, 14.0).color(look.waiting)))
        .child(text(words).font(TINY_MEDIUM).color(look.text))
        .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.muted))
        .on_press(|app: &mut App, tx: &mut Tx| then_show(app, tx, Main::go_to_end));
    if queued > 0 {
        button.help(format!("{queued} queued"))
    } else {
        button
    }
}

/// The marks of the user's messages at the side, with the way to the one before and after.
fn overview(look: &Look, main: &Main) -> Option<El> {
    let items = main.navigate.turns.len();
    let (width, height) = main.navigate.size;
    if items < navigate::OVERVIEW_MIN || height <= 0.0 {
        return None;
    }
    let column = (width - 2.0 * main.lane_pad()).min(look.column);
    let gutter = ((width - column) / 2.0).max(0.0).floor();
    // In a narrow gutter only a thin strip is left, unseen until the pointer is over it.
    let narrow = gutter < 48.0;
    let (left, wide) = if narrow {
        (0.0, gutter.min(8.0))
    } else {
        (32.0, (gutter - 32.0).min(40.0))
    };
    if wide <= 0.0 {
        return None;
    }
    // The buttons end where the words begin, as the marks do.
    let across = (gutter - left).min(20.0);
    let tall = navigate::overview_height(items, height);
    let marks = navigate::mark_count(items, tall);
    let hover = main.navigate.hover.filter(|&at| at < items);
    let active = hover.map(|at| navigate::mark_index(at, items, marks));
    // Which marks stand for a turn that is in sight.
    let mut lit = vec![false; marks];
    for number in navigate::turns_in_sight(&main.navigate.turns, &main.navigate.seen) {
        lit[navigate::mark_index(number, items, marks)] = true;
    }
    let shown = !narrow || main.navigate.over;
    let lines = lit.into_iter().enumerate().map(|(mark, lit)| {
        let apart = active.map(|at| at.abs_diff(mark));
        let long = match apart {
            Some(0) => 24.0,
            Some(1) => 16.0,
            Some(2) => 10.0,
            _ => 8.0,
        };
        // The longest would reach into the words where the gutter has just room for the marks.
        let long = f32::min(long, gutter - left - 2.0);
        let color = match (apart, lit) {
            (_, true) => look.text.alpha(0.55),
            (Some(0), false) => look.muted.alpha(0.6),
            _ => look.muted.alpha(0.25),
        };
        el().key(own_key(main, &format!("overview-mark-{mark}")))
            .w(long)
            .h(2.0)
            .radius(1.0)
            .fill(color)
    });
    let rail = col()
        .key("overview-rail")
        .role("button")
        .focusable(true)
        .label("Jump to message")
        .w(wide)
        .h(tall.max(2.0) + 2.0)
        .justify_between()
        .opacity(if shown { 1.0 } else { 0.0 })
        .hit()
        .children(lines)
        .on_pointer_move_local(move |app: &mut App, event: PointerEvent, tx: &mut Tx| {
            let at = navigate::index_at(items, tall, event.y);
            match app.main_mut() {
                Some(main) if main.navigate.hover != at => main.navigate.hover = at,
                _ => tx.live_only(),
            }
        })
        .on_press(|app: &mut App, tx: &mut Tx| {
            then_show(app, tx, |main| {
                if let Some(at) = main.navigate.hover.or_else(|| main.current_turn()) {
                    main.go_to_turn(at);
                }
            });
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| rail_key(app, items, event, tx))
        .on_focus_change(|app: &mut App, focused: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.navigate.hover = focused.then(|| main.current_turn().unwrap_or(0));
            }
        });
    let beside = |key: &'static str, label: &'static str, sign, forward: bool| {
        let none = main.turn_beside(forward).is_none();
        let button = IconButton::new(sign, label)
            .size(Square::Micro)
            .variant(Variant::Ghost)
            .icon_size(across.min(14.0))
            .icon_color(look.text)
            .help(label)
            .unavailable(none)
            .build(look.paint())
            .key(key)
            .w(across)
            .opacity(if main.navigate.over { 1.0 } else { 0.0 })
            .hit();
        if none {
            return button;
        }
        button.on_press(move |app: &mut App, tx: &mut Tx| {
            then_show(app, tx, |main| {
                main.step_turn(forward);
            });
        })
    };
    // As wide as its widest part, so that the buttons are centred over the marks' start.
    let room = tall.max(2.0) + 2.0 + 2.0 * 26.0;
    Some(
        col()
            .key("overview")
            // It is known a picture after the words it belongs to.
            .transition(Transition::none())
            .role("navigation")
            .label("Messages")
            .w(left + wide.max(across))
            .pl(left)
            .h(room)
            .gap(6.0)
            .anchored(
                own_key(main, TOP),
                Side::Bottom,
                Align::Start,
                ((height - room) / 2.0).max(0.0),
            )
            .on_hover_change(|app: &mut App, over: bool, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.navigate.over = over;
                    if !over {
                        main.navigate.hover = None;
                    }
                }
            })
            .child(beside(
                "overview-previous",
                "Previous turn",
                &icons::CHEVRON_UP,
                false,
            ))
            .child(rail)
            .child(beside(
                "overview-next",
                "Next turn",
                &icons::CHEVRON_DOWN,
                true,
            ))
            .children(hover.map(|at| card(look, main, at, active.unwrap_or(0)))),
    )
}

/// The message under the pointer, and the end of the answer to it.
fn card(look: &Look, main: &Main, at: usize, mark: usize) -> El {
    let turns = &main.navigate.turns;
    let first = turns.get(at).copied().unwrap_or(0);
    let next = turns.get(at + 1).copied().unwrap_or(main.rows.len());
    let said = main.rows.get(first).and_then(|entry| match &entry.row {
        Row::Item(item) => match &item.kind {
            Kind::User { text, .. } => navigate::user_preview(text),
            _ => None,
        },
        _ => None,
    });
    let turn = main.rows.get(first + 1..next).unwrap_or_default();
    let answer = turn.iter().rev().find_map(|entry| match &entry.row {
        Row::Item(item) | Row::Answer(item) => match &item.kind {
            Kind::Assistant { text, .. } => navigate::preview(text),
            _ => None,
        },
        _ => None,
    });
    col()
        .key("overview-card")
        .role("tooltip")
        .w(320.0)
        .padding(12.0)
        .gap(4.0)
        .radius(values::CARD)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .anchored(
            own_key(main, &format!("overview-mark-{mark}")),
            Side::Right,
            Align::Center,
            16.0,
        )
        .child(
            text(said.unwrap_or_else(|| "User message".to_owned()))
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .children(answer.map(|answer| {
            text(answer)
                .font(SMALL)
                .color(look.muted)
                .wrap()
                .max_lines(3)
        }))
}

fn rail_key(app: &mut App, items: usize, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
        return false;
    }
    let at = main.navigate.hover.or_else(|| main.current_turn());
    let at = at.unwrap_or(0).min(items.saturating_sub(1));
    let next = match event.key {
        Key::Down => (at + 1).min(items.saturating_sub(1)),
        Key::Up => at.saturating_sub(1),
        Key::Home => 0,
        Key::End => items.saturating_sub(1),
        Key::Enter => {
            main.go_to_turn(at);
            show(main, tx);
            return true;
        }
        Key::Escape if main.navigate.hover.is_some() => {
            main.navigate.hover = None;
            return true;
        }
        _ => return false,
    };
    main.navigate.hover = Some(next);
    true
}

fn typed(app: &mut App, side: Option<&str>, tx: &mut Tx) {
    let now = app.time();
    let main = app.main_mut();
    if let Some(due) = main.and_then(|main| main.find_typed_in(side, now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

/// The field that is written in there has the keyboard again.
fn close(app: &mut App, side: Option<&str>, tx: &mut Tx) {
    let Some(main) = app.main_mut() else { return };
    main.close_find_of(side);
    match side {
        Some(side) if main.writes_beside(side) => {
            pane_view::focus(main, tx, &format!("{SIDE_FIELD}{side}"));
        }
        // It takes no messages.
        Some(_) => tx.blur(),
        None => composer::focus(main, tx),
    }
}

fn step(app: &mut App, side: Option<&str>, forward: bool, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.step_find(side, forward);
        show_in(main, side, tx);
    }
}

/// Return goes to the next hit, with Shift to the one before; Escape closes.
fn field_keys(app: &mut App, side: Option<&str>, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.alt || mods.cmd || mods.ctrl {
        return false;
    }
    match event.key {
        Key::Enter => step(app, side, !mods.shift, tx),
        Key::Escape => close(app, side, tx),
        _ => return false,
    }
    true
}

/// Escape on a button of the bar closes it as in its field.
fn button_keys(app: &mut App, side: Option<&str>, event: &KeyEvent, tx: &mut Tx) -> bool {
    let closes = event.key == Key::Escape && event.mods == Mods::default();
    if closes {
        close(app, side, tx);
    }
    closes
}

/// Whether Escape anywhere else closes this bar too: the keyboard is in its conversation, or
/// nowhere. One in the other of a thread and its side chat, in another pane or on another server's
/// side of the window is for what is there.
fn escape_is_for(main: &Main, side: Option<&str>) -> bool {
    let here = main.pane() == main.keyboard_pane() && !main.beside.behind;
    here && main.side_has_keyboard() == side
}

/// The bar of the find in the side chat `thread`, in a pane `wide` points across.
pub(crate) fn side_bar(look: &Look, main: &Main, thread: &str, wide: f32) -> Option<El> {
    let find = main.find_of(Some(thread))?;
    Some(find_bar(look, main, Some(thread), find, (wide, 0.0)))
}

/// `wide`: of the conversation. `room`: what stays free at its end.
fn find_bar(
    look: &Look,
    main: &Main,
    side: Option<&str>,
    find: &Find,
    (wide, room): (f32, f32),
) -> El {
    let pane = main.pane();
    let of: Of = side.map(Into::into);
    let [edited, changed, pressed] = [&of, &of, &of].map(Of::clone);
    let query = match side {
        Some(side) => main.side_field_drawn(side, &find.query),
        None => Cow::Borrowed(&find.query),
    };
    let field = TextInput::new(&query)
        .label("Find in thread")
        .placeholder("Find in thread")
        .width(None)
        .height(BUTTON)
        .text_style(SMALL)
        .on_change(move |app: &mut App, tx: &mut Tx| typed(app, changed.as_deref(), tx))
        .on_edit(move |app: &mut App| match edited.as_deref() {
            // The pane that the keyboard left does not take it from the other one.
            Some(side) => app.field_of(pane, |main| {
                if main.side_goes_on_elsewhere(pane, side) {
                    return None;
                }
                Some(&mut main.find_mut(Some(side))?.query)
            }),
            None => app.text_in(pane, |pane| Some(&mut pane.navigate.find.as_mut()?.query)),
        })
        .build(&look.kit)
        .key(FIELD)
        .radius(values::CONTROL)
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            field_keys(app, pressed.as_deref(), event, tx)
        });
    let button = |key: &'static str, label: &'static str, sign, off: bool| {
        IconButton::new(sign, label)
            .variant(Variant::GhostMuted)
            .icon_size(14.0)
            .help(label)
            .unavailable(off)
            .build(look.paint())
            .key(key)
    };
    let step_button = |key, label, sign, forward: bool| {
        let one = button(key, label, sign, !find.steps());
        if !find.steps() {
            return one;
        }
        // The keyboard stays in the field, so that Return goes on from where the press led.
        let of = of.clone();
        one.preserve_focus_on_press(true)
            .on_press(move |app: &mut App, tx: &mut Tx| step(app, of.as_deref(), forward, tx))
    };
    let none = !find.words.is_empty() && !find.searching && !find.failed && !find.steps();
    let label = find.label();
    // In a narrow pane it keeps to the pane.
    let wide = BAR_WIDTH.min(wide - 2.0 * BAR_ASIDE);
    let [retried, closed, left, escaped, entered] = [&of; 5].map(Of::clone);
    let bar = row()
        .key("thread-find")
        .role("search")
        .label("Find in thread")
        .w(wide)
        .h(38.0)
        .px(4.0)
        .gap(2.0)
        .items_center()
        .radius(values::CARD)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hit()
        // It ends here: `hit` alone lets the pointer through to what is underneath.
        .preserve_focus_on_press(true)
        .on_press(|_: &mut App| {})
        .child(col().grow(1.0).min_w(0.0).child(field))
        .child(
            text(label)
                .key("thread-find-count")
                .role("status")
                .font(TINY)
                .color(if none { look.failed } else { look.muted })
                .mx(4.0),
        )
        .children(find.failed.then(|| {
            Button::new("Retry")
                .size(Size::Xs)
                .variant(Variant::Ghost)
                .build(look.paint())
                .key("thread-find-retry")
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.retry_find(retried.as_deref());
                    }
                })
        }))
        .child(step_button(
            "thread-find-previous",
            "Previous match",
            &icons::CHEVRON_UP,
            false,
        ))
        .child(step_button(
            "thread-find-next",
            "Next match",
            &icons::CHEVRON_DOWN,
            true,
        ))
        .child(
            button("thread-find-close", "Close find", &icons::CLOSE, false)
                .on_press(move |app: &mut App, tx: &mut Tx| close(app, closed.as_deref(), tx)),
        )
        .on_focus_within_change(move |app: &mut App, within: bool, _: &mut Tx| {
            let find = app
                .main_mut()
                .and_then(|main| main.find_mut(entered.as_deref()));
            if let Some(find) = find.filter(|_| within) {
                find.in_bar = true;
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            button_keys(app, left.as_deref(), event, tx)
        });
    let bar = if escape_is_for(main, side) {
        // The keyboard stays where it is.
        bar.on_escape(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_find_of(escaped.as_deref());
            }
        })
        .escape_band(keys::FIND)
    } else {
        bar
    };
    let top = side.map_or_else(|| own_key(main, TOP), |side| side_top(main, side));
    col()
        // Keyed: what else lies over the conversation comes and goes with the pane's width.
        .key("thread-find-place")
        .pr(room)
        .anchored(top, Side::Bottom, Align::End, 10.0)
        .child(bar)
}
