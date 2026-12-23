//! What lies over the conversation to get around in it: the button to its end, the overview of the
//! user's messages at its left side, and the find bar. After the web app's `TimelineOverlays.tsx`,
//! `TimelineMinimap.tsx` and `ThreadFindBar.tsx`.

use rune::{
    Align, El, Key, KeyEvent, PointerEvent, Side, TextHighlight, Tx, col, el, icon, row, text,
};
use rune_kit::TextInput;
use talia_native_client::navigate::{self, TARGET_OFFSET};
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;

use crate::app::navigate::{Find, Scroll, WAKE};
use crate::app::{App, Main, PaneId};
use crate::look::{COLUMN, COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::thread::SCROLL;
use crate::{composer, icons};

pub const FIELD: &str = "thread-find-field";
/// A row of which only this much still shows at the top is not the one being read.
pub const INSET: f32 = TARGET_OFFSET + 1.0;
/// The key of the shown hit's mark, for scrolling to it.
const HIT: &str = "thread-find-hit";
const BUTTON: f32 = 28.0;
const BAR_WIDTH: f32 = 340.0;

/// The key of this pane's element, for what is found by its key: beside others, every pane has one
/// of each.
fn own_key(main: &Main, key: &str) -> String {
    if main.panes().len() > 1 {
        format!("pane:{}/panel/{key}", main.place())
    } else {
        key.to_owned()
    }
}

/// Carries out a jump that is waiting.
pub fn show(main: &mut Main, tx: &mut Tx) {
    let Some(scroll) = main.take_scroll() else {
        return;
    };
    let timeline = own_key(main, SCROLL);
    match scroll {
        Scroll::End => tx.scroll_to_bottom(timeline),
        Scroll::Top(row) => {
            tx.release_stick_bottom(timeline);
            tx.scroll_key_to(row, TARGET_OFFSET);
        }
        Scroll::Hit(row) => {
            tx.release_stick_bottom(timeline.clone());
            tx.scroll_center_highlight_unless_visible_in(timeline, row, HIT);
        }
    }
}

fn then_show(app: &mut App, tx: &mut Tx, act: impl FnOnce(&mut Main)) {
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
        let changed = main.navigate.away == at_end;
        main.navigate.away = !at_end;
        changed
    })
}

/// The rows in sight.
pub fn seen(app: &mut App, pane: PaneId, rows: rune::VisibleRows) -> bool {
    in_pane(app, pane, |main| {
        let changed = main.navigate.seen != rows.overlapping;
        main.navigate.seen = rows.overlapping;
        changed
    })
}

fn in_pane(app: &mut App, pane: PaneId, run: impl FnOnce(&mut Main) -> bool) -> bool {
    let done = app.main_mut().and_then(|main| main.in_pane(pane, run));
    done.unwrap_or(false)
}

/// `chat.find` in the thread. False when there is nothing to find in.
pub(crate) fn find_in_thread(main: &mut Main, tx: &mut Tx) -> bool {
    let now = tx.unix_ms();
    if !main.open_find(now) {
        return false;
    }
    if let Some(due) = main.find_tick(now) {
        tx.wake_at_unix_key(WAKE, due);
    }
    focus_field(main, tx);
    true
}

fn focus_field(main: &Main, tx: &mut Tx) {
    if main.panes().len() > 1 {
        tx.focus_when_shown_in(format!("pane:{}", main.place()), FIELD, false);
    } else {
        tx.focus_when_shown(FIELD, false);
    }
}

/// `thread.previousTurn` and `thread.nextTurn`.
pub(crate) fn turn(main: &mut Main, tx: &mut Tx, forward: bool) -> bool {
    let went = main.step_turn(forward);
    show(main, tx);
    went
}

/// A row with the hits of the find in its words marked; `shown` is the one that is gone to.
pub fn mark(look: &Look, row: El, words: &str, shown: Option<u64>) -> El {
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

/// Everything that lies over the conversation.
pub fn overlays(app: &App, main: &Main, dark: bool) -> Vec<El> {
    let look = app.look(dark);
    let mut over = Vec::new();
    if main.thread().is_none() || main.rows.is_empty() {
        return over;
    }
    over.extend(overview(look, main));
    if let Some(find) = &main.navigate.find {
        over.push(find_bar(look, main, find));
    } else if main.navigate.away {
        over.push(to_end(look, main));
    }
    over
}

/// "Scroll to end", which says so when an approval waits there.
fn to_end(look: &Look, main: &Main) -> El {
    let (own, below) = main.navigate.approvals;
    let total = own + below;
    let words = match (own, total) {
        (_, 0) => "Scroll to end".to_owned(),
        (1.., 1) => "Approval waiting".to_owned(),
        (1.., _) => format!("{total} approvals waiting"),
        (0, 1) => "Subagent approval waiting".to_owned(),
        (0, _) => format!("{below} subagent approvals waiting"),
    };
    let queued = main.thread().map_or(0, |thread| thread.queued.len());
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
            own_key(main, SCROLL),
            Side::Bottom,
            Align::Center,
            -(28.0 + 10.0),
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
    let column = (width - 2.0 * COLUMN_PAD).min(COLUMN);
    let gutter = ((width - column) / 2.0).max(0.0).floor();
    // In a narrow gutter only a thin strip is left, unseen until the pointer is over it.
    let narrow = gutter < 32.0 + 14.0;
    let (left, wide) = if narrow {
        (0.0, gutter.min(8.0))
    } else {
        (32.0, (gutter - 32.0).min(40.0))
    };
    if wide <= 0.0 {
        return None;
    }
    let tall = navigate::overview_height(items, height);
    let marks = navigate::mark_count(items, tall);
    let hover = main.navigate.hover.filter(|&at| at < items);
    let active = hover.map(|at| navigate::mark_index(at, items, marks));
    // Which marks stand for a turn that is in sight.
    let mut lit = vec![false; marks];
    for (number, &row) in main.navigate.turns.iter().enumerate() {
        let next = main.navigate.turns.get(number + 1).copied();
        if navigate::turn_in_sight(row, next, &main.navigate.seen) {
            lit[navigate::mark_index(number, items, marks)] = true;
        }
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
        let color = match (apart, lit) {
            (_, true) => look.text.alpha(0.55),
            (Some(0), false) => look.muted.alpha(0.6),
            _ => look.muted.alpha(0.25),
        };
        el().key(format!("overview-mark-{mark}"))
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
        let button = el()
            .key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .help(label)
            .size(20.0, 20.0)
            .radius(6.0)
            .center()
            .opacity(if main.navigate.over { 1.0 } else { 0.0 })
            .child(icon(sign, 14.0).color(look.text))
            .hit();
        if main.turn_beside(forward).is_none() {
            return button
                .aria_disabled(true)
                .opacity(if main.navigate.over { 0.35 } else { 0.0 });
        }
        button
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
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
            .role("navigation")
            .label("Messages")
            .w(wide.max(20.0))
            .h(room)
            .gap(6.0)
            .anchored(
                own_key(main, SCROLL),
                Side::Left,
                Align::Center,
                -(left + wide.max(20.0)),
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
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .anchored(
            own_key(
                main,
                &format!("overview/overview-rail/overview-mark-{mark}"),
            ),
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

fn typed(app: &mut App, tx: &mut Tx) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| main.find_typed(now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

fn close(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.close_find();
        composer::focus(tx);
    }
}

fn step(app: &mut App, forward: bool, tx: &mut Tx) {
    then_show(app, tx, |main| {
        main.step_find(forward);
    });
}

/// Return goes to the next hit, with Shift to the one before; Escape closes.
fn keys(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.alt || mods.cmd || mods.ctrl {
        return false;
    }
    match event.key {
        Key::Enter => step(app, !mods.shift, tx),
        Key::Escape => close(app, tx),
        _ => return false,
    }
    true
}

fn find_bar(look: &Look, main: &Main, find: &Find) -> El {
    let pane = main.pane();
    let field = TextInput::new(&find.query)
        .label("Find in thread")
        .placeholder("Find in thread")
        .width(None)
        .height(BUTTON)
        .text_style(SMALL)
        .on_change(typed)
        .on_edit(move |app: &mut App| {
            app.text_in(pane, |pane| Some(&mut pane.navigate.find.as_mut()?.query))
        })
        .build(&look.kit)
        .key(FIELD)
        .radius(8.0)
        .on_key_preview(keys);
    let button = |key: &'static str, label: &'static str, sign| {
        el().key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .help(label)
            .size(BUTTON, BUTTON)
            .radius(8.0)
            .center()
            .child(icon(sign, 14.0).color(look.muted))
    };
    let step_button = |key, label, sign, forward: bool| {
        let one = button(key, label, sign);
        if !find.steps() {
            return one.aria_disabled(true).opacity(0.4);
        }
        // The keyboard stays in the field, so that Return goes on from where the press led.
        one.hover_fill(look.hover)
            .preserve_focus_on_press(true)
            .on_press(move |app: &mut App, tx: &mut Tx| step(app, forward, tx))
    };
    let none = !find.words.is_empty() && !find.searching && !find.failed && !find.steps();
    let label = find.label();
    row()
        .key("thread-find")
        .role("search")
        .label("Find in thread")
        .w(BAR_WIDTH)
        .h(38.0)
        .px(4.0)
        .gap(2.0)
        .items_center()
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hit()
        .anchored(own_key(main, SCROLL), Side::Top, Align::End, -(38.0 + 10.0))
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
            row()
                .key("thread-find-retry")
                .role("button")
                .focusable(true)
                .label("Retry")
                .h(24.0)
                .px(8.0)
                .items_center()
                .radius(7.0)
                .hover_fill(look.hover)
                .child(text("Retry").font(TINY_MEDIUM).color(look.text))
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.retry_find();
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
            button("thread-find-close", "Close find", &icons::CLOSE)
                .hover_fill(look.hover)
                .on_press(close),
        )
}
