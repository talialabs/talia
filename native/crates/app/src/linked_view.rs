//! The tab of a thread on a linked machine this app is not connected to (`LinkedThreadPane`): its
//! conversation and, where a message field would be, that it is only read.

use rune::{
    El, GrowthSpec, ScrollPos, ScrollSource, ScrollSpec, Tx, col, el, icon, memo, row, text,
};
use talia_native_client::linked::{self, Failure};
use talia_native_client::timeline::Row;
use talia_native_parts::values;

use crate::app::linked::{Connect, Read};
use crate::app::navigate::near_end;
use crate::app::right::Surface;
use crate::app::{App, Main, PaneId};
use crate::broadcast_view;
use crate::group_box::{self, Lines, Places};
use crate::line_stays::{self, Spot};
use crate::look::{COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::select_all::SelectAll as _;
use crate::{icons, pane_view, thread};

mod rows;

/// How far the words keep from the panel's sides, as in a side chat.
const INSET: f32 = 2.0 * COLUMN_PAD;

pub fn pane(app: &App, main: &Main, dark: bool, machine: &str, thread: &str) -> El {
    let look = app.look(dark);
    let frame = col()
        .key(format!("linked-pane-{}", linked::prefix(machine, thread)))
        .role("group")
        .label("Linked thread")
        .grow(1.0)
        .min_h(0.0);
    let Some(read) = main.linked(machine, thread) else {
        return frame;
    };
    let via = main.machine_name().to_owned();
    let working = read.view().is_some_and(linked::working);
    let body = match read.view() {
        Some(_) => conversation(
            dark,
            read,
            (main.pane(), main.place()),
            look.versioned(broadcast_view::of_main(main, main.linked_revision())),
        ),
        None => waiting(look, read, machine, thread),
    };
    let warning = read.view().and(read.failure()).map(|failure| {
        let detail = format!("{} Showing what was read before.", failure.detail);
        let failure = Failure {
            detail,
            ..failure.clone()
        };
        alert(look, &failure, look.waiting, machine, thread).key("linked-warning")
    });
    frame
        .child(header(look, main, read))
        .child(body)
        .children(warning)
        .children(connect_notice(look, read))
        .child(footer(look, read, &via, working))
}

/// Its title, the way back to the subagents where it was opened from them, and where it is.
fn header(look: &Look, main: &Main, read: &Read) -> El {
    let back = main.has_subagents().then(|| {
        let name = "Back to subagents";
        el().key("linked-back")
            .role("button")
            .focusable(true)
            .label(name)
            .help(name)
            .size(28.0, 28.0)
            .center()
            .radius(8.0)
            .hover_fill(look.hover)
            .child(icon(&icons::BACK, 14.0).color(look.muted))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_surface(Surface::Subagents);
                }
            })
    });
    let line = row()
        .key("linked-header")
        .h(36.0)
        .pl(COLUMN_PAD)
        .pr(12.0)
        .gap(8.0)
        .items_center()
        .children(back)
        .child(
            text(read.title())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            text(format!("on {}", read.label()))
                .font(TINY)
                .color(look.muted),
        );
    col().child(line).child(el().h(1.0).fill(look.line))
}

/// Until there is something to read: that it is being read, or why it cannot be.
fn waiting(look: &Look, read: &Read, machine: &str, thread: &str) -> El {
    let said = match read.failure() {
        Some(failure) => alert(look, failure, look.failed, machine, thread),
        None => row().px(INSET).py(12.0).gap(8.0).role("status").child(
            text(format!("Reading from {}…", read.label()))
                .font(SMALL)
                .color(look.muted),
        ),
    };
    col().key("linked-waiting").grow(1.0).min_h(0.0).child(said)
}

fn alert(look: &Look, failure: &Failure, ink: rune::Color, machine: &str, thread: &str) -> El {
    let (machine, thread) = (machine.to_owned(), thread.to_owned());
    let again = failure.retryable.then(|| {
        row().justify_end().child(
            row()
                .key("linked-retry")
                .role("button")
                .focusable(true)
                .label("Try again")
                .h(28.0)
                .px(10.0)
                .radius(8.0)
                .items_center()
                .border(1.0, look.line)
                .hover_fill(look.hover)
                .child(text("Try again").font(SMALL_MEDIUM).color(look.text))
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.retry_linked(&machine, &thread);
                    }
                }),
        )
    });
    let detail = (!failure.detail.is_empty()).then(|| {
        text(failure.detail.as_str())
            .font(SMALL)
            .color(look.text)
            .wrap()
    });
    let card = col()
        .role("alert")
        .label(failure.title.clone())
        .padding(12.0)
        .gap(6.0)
        .radius(values::ROW_CARD)
        .border(1.0, ink.alpha(0.5))
        .child(
            text(failure.title.as_str())
                .font(SMALL_MEDIUM)
                .color(ink)
                .wrap(),
        )
        .children(detail)
        .children(again);
    col().px(INSET).py(8.0).child(card)
}

/// Over an unencrypted way to the shown server.
const BY_HAND: &str = "This device is paired without a code of yours only while you are connected \
     over Talia Connect, HTTPS or SSH. Create a code on it, then add it to this device as an \
     environment.";

/// How "Connect to interact" goes.
fn connect_notice(look: &Look, read: &Read) -> Option<El> {
    let (title, detail, host) = match read.connect() {
        Connect::Idle => return None,
        Connect::Connecting => (format!("Connecting to {}…", read.label()), None, None),
        Connect::Unreachable(label) => (
            format!("{label} is not reachable from this device"),
            Some(
                "Join a network it is on, such as its Tailscale network, and try again. You can \
                 keep reading here.",
            ),
            None,
        ),
        Connect::Code { label, host } => (
            format!("{label} needs a pairing code"),
            Some("Create one on it, then add it to this device as an environment."),
            Some(host.clone()),
        ),
        Connect::Withheld(label) => (
            format!("{label} needs a pairing code"),
            Some(BY_HAND),
            Some(None),
        ),
    };
    let detail = detail.map(|detail| text(detail).font(SMALL).color(look.muted).wrap());
    let enter = host.map(|host| {
        let (machine, name) = (read.at().0.to_owned(), read.label().to_owned());
        row().justify_end().child(
            button(look, "linked-enter-code", "Enter code", false).on_press(
                move |app: &mut App| {
                    app.pair_by_hand(host.as_deref(), &machine, &name);
                },
            ),
        )
    });
    let card = col()
        .role("status")
        .label(title.clone())
        .padding(12.0)
        .gap(6.0)
        .radius(values::ROW_CARD)
        .border(1.0, look.line)
        .child(text(title).font(SMALL_MEDIUM).color(look.text).wrap())
        .children(detail)
        .children(enter);
    Some(
        col()
            .key("linked-connect")
            .px(COLUMN_PAD)
            .py(4.0)
            .child(card),
    )
}

/// A small bordered button; `off` shows it but takes no press.
fn button(look: &Look, key: &str, label: &str, off: bool) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .aria_disabled(off)
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .radius(8.0)
        .items_center()
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .child(
            text(label)
                .font(SMALL_MEDIUM)
                .color(if off { look.muted } else { look.text }),
        )
}

/// What stands in place of the message field: nothing can be sent from here.
fn footer(look: &Look, read: &Read, via: &str, working: bool) -> El {
    let label = read.label();
    let connecting = matches!(read.connect(), Connect::Connecting);
    let (machine, thread) = read.at();
    let (machine, thread) = (machine.to_owned(), thread.to_owned());
    let connect = button(
        look,
        "linked-connect-button",
        "Connect to interact",
        connecting,
    );
    let connect = match connecting {
        true => connect,
        false => connect.on_press(move |app: &mut App| app.connect_linked(&machine, &thread)),
    };
    let bar = row()
        .key("linked-bar")
        .role("group")
        .label("Read-only")
        .w_full()
        .min_h(44.0)
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        // The button goes under the words where they have no room beside it.
        .flex_wrap()
        .justify_end()
        .radius(values::CARD)
        .border(1.0, look.line)
        .child(icon(&icons::EYE, 16.0).color(look.muted))
        .child(text("Read-only").font(SMALL_MEDIUM).color(look.text))
        .child(
            text(format!("On {label} via {via}"))
                .font(SMALL)
                .color(look.muted)
                .truncate()
                .grow(1.0)
                .shrink()
                .flex_basis(90.0)
                .min_w(0.0),
        )
        .children(working.then(|| text("Working").font(SMALL).color(look.muted)))
        .child(connect);
    col()
        .key("linked-foot")
        .px(COLUMN_PAD)
        .pb(12.0)
        .pt(4.0)
        .child(bar)
}

/// A row of the thread `at`, when it is scrolled to.
fn row_at(
    app: &App,
    main: &Main,
    pane: PaneId,
    dark: bool,
    at: &(String, String),
    index: usize,
) -> El {
    let Some(read) = main.linked(&at.0, &at.1) else {
        return el();
    };
    let lines = read.rows(pane);
    let Some(line) = lines.get(index) else {
        return el();
    };
    let tight = lines.get(index + 1).is_some_and(|next| match next {
        Row::Item(item) => crate::rows::is_step(item),
        Row::Group { .. } | Row::Live { .. } | Row::Thinking { .. } => true,
        _ => false,
    });
    let aside = main.linked_aside(read, line);
    let now = matches!(line, Row::Working { paused: None, .. }).then_some(app.now / 1_000);
    let heads = crate::rows::heads(lines.iter().take(index + 1));
    let deps = (
        (main.linked_revision(), heads),
        dark,
        now,
        main.code_blocks.version(),
        main.pane(),
        talia_native_client::time::hour12(),
        broadcast_view::on(app),
        app.look(dark).stamp,
    );
    // It is built when it is scrolled to, so the walk over the pane misses it.
    memo(line.key(), deps, || {
        let look = app.look(dark);
        let open = main.open.contains(line.key());
        let row = rows::view(app, main, look, dark, read, line, &aside, open, tight);
        let row = broadcast_view::shown(app, pane_view::own(main.pane(), row));
        if heads { row.no_scroll_anchor() } else { row }
    })
}

/// The keys down to what scrolls in the thread of this name ([`linked::prefix`]).
pub(crate) fn timeline(prefix: &str) -> String {
    format!("linked-pane-{prefix}/linked-timeline")
}

fn conversation(dark: bool, read: &Read, (pane, place): (PaneId, &str), revision: u64) -> El {
    let (machine, thread) = read.at();
    let at = (machine.to_owned(), thread.to_owned());
    let (of_key, of_row, of_height) = (at.clone(), at.clone(), at.clone());
    let (of_older, of_near) = (at.clone(), at.clone());
    let places = Places::of(read.rows(pane).iter());
    let (key_places, row_places) = (places.clone(), places.clone());
    let count = places.count();
    let drawn = col()
        .key("rows")
        .role("log")
        .label("Conversation of the thread")
        .w_full()
        .px(INSET)
        .pb(16.0)
        .one_selection("rows")
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            80.0,
            move |app: &App, place| {
                let read = app
                    .main_with(pane)
                    .and_then(|main| main.linked(&of_key.0, &of_key.1));
                let at = key_places.rows(place).start;
                let row = read.and_then(|read| read.rows(pane).get(at));
                row.map_or("".into(), group_box::place_key)
            },
            broadcast_view::rows(move |app: &App, place| {
                let rows = row_places.rows(place);
                let row = |main: &Main| {
                    let steps = { main.linked(&of_row.0, &of_row.1) }
                        .and_then(|read| {
                            let lines = read.rows(pane);
                            Some((lines, lines.get(rows.clone())?))
                        })
                        .filter(|(_, steps)| matches!(steps.first(), Some(Row::Member(_))));
                    let Some((all, steps)) = steps else {
                        return row_at(app, main, pane, dark, &of_row, rows.start);
                    };
                    let keys: Vec<&str> = steps.iter().map(Row::key).collect();
                    let head = rows.start.checked_sub(1).and_then(|at| all.get(at));
                    let live = matches!(head, Some(Row::Live { .. }));
                    let (of_key, of_row) = (of_row.clone(), of_row.clone());
                    let lines = Lines {
                        key: move |app: &App, index| {
                            let read = app
                                .main_with(pane)
                                .and_then(|main| main.linked(&of_key.0, &of_key.1));
                            let row = read.and_then(|read| read.rows(pane).get(index));
                            row.map_or_else(String::new, |row: &Row| row.key().to_owned())
                        },
                        draw: move |app: &App, index| {
                            let row = |main: &Main| row_at(app, main, pane, dark, &of_row, index);
                            app.drawn_pane(pane, row).unwrap_or_else(el)
                        },
                        version: revision,
                    };
                    let room = group_box::view(
                        app.look(dark),
                        main,
                        pane,
                        rows.clone(),
                        &keys,
                        live,
                        lines,
                    );
                    pane_view::own(pane, room)
                };
                app.drawn_pane(pane, row).unwrap_or_else(el)
            }),
        )
        .virtual_rows_version(revision)
        .virtual_row_estimates(move |app: &App, place| {
            let rows = places.rows(place);
            let read = app.main_with(pane)?.linked(&of_height.0, &of_height.1)?;
            Some(match read.rows(pane).get(rows.start)? {
                Row::Member(_) => group_box::estimate(rows.len()),
                row => thread::estimate(row),
            })
        })
        .on_visible_rows(move |app: &mut App, visible| {
            let first = visible.start == 0 && !visible.is_empty();
            let at = (&*of_older.0, &*of_older.1);
            let main = app.main_with_mut(pane);
            main.is_some_and(|main| main.linked_first_in_sight(pane, at, first))
        });
    let prefix = linked::prefix(machine, thread);
    let spot = Spot {
        pane,
        timeline: timeline(&prefix),
        thread: prefix,
        place: Some(place.to_owned()),
    };
    let (laid, seen) = (spot.clone(), spot.clone());
    col()
        .key("linked-timeline")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .on_wheel(crate::navigate_view::hears_wheel(
            pane,
            spot.timeline.clone(),
        ))
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            if let Some(main) = app.main_with_mut(pane) {
                main.lines.stands(tx, &laid, rect);
            }
            tx.live_only();
        })
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            let by_hand = matches!(at.source, ScrollSource::Direct | ScrollSource::Momentum);
            let now = app.time();
            let of = (&*of_near.0, &*of_near.1);
            let mut main = app.main_with_mut(pane);
            if let Some(main) = &mut main {
                main.lines
                    .heads(tx, pane, &seen.timeline, &at, by_hand, now);
                main.lines.moved(tx, &seen, &at, !near_end(&at));
            }
            if !main.is_some_and(|main| main.linked_near(pane, of, &at, by_hand, now)) {
                tx.live_only();
            }
        })
        .child(drawn)
        .children(line_stays::mark(spot))
}
