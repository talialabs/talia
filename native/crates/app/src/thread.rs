//! The open thread: its rows, and under them the message field.

use rune::{
    El, GrowthSpec, ScrollPos, ScrollSource, ScrollSpec, Tx, col, el, icon, memo, row, text,
};
use talia_native_client::glance;
use talia_native_client::issues::ago;
use talia_native_client::thread::{Kind, ThreadView};
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::wake_label;
use talia_native_client::timeline::Row;

use crate::app::guest_share::MISSING;
use crate::app::{App, Entry, Main, PaneId, quotes, reading_place};
use crate::broadcast_view;
use crate::group_box::{self, Lines};
use crate::guest_share_view;
use crate::line_stays::{self, Spot};
use crate::look::{COLUMN_PAD, Look, SMALL, TINY, WORK};
use crate::media;
use crate::pressed_words;
use crate::rows::{self, Shown};
use crate::select_all::SelectAll as _;
use crate::{
    browser_float_view, composer, find_view, icons, machines_map_view, missing_folder_view,
    navigate_view, own_page_view, pane_view, pill_view, setup_card, subagent, tabs_view,
};
use talia_native_client::appearance;

/// The key of the scrolled rows.
pub const SCROLL: &str = "timeline";
/// The room under its last row.
pub(crate) const END: &str = "timeline-end";

/// `details`: the details card is beside it.
pub(crate) fn view(
    app: &App,
    cx: &pill_view::Frame,
    main: &Main,
    dark: bool,
    details: bool,
    narrow: bool,
) -> El {
    let look = app.look(dark);
    let not_synced = { main.thread() }
        .filter(|thread| thread.loaded && thread.problem.is_some())
        .map(|_| not_synced(look));
    let syncing = main.sync_words().map(|words| syncing(look, words));
    let asking = main.asks_under();
    let asking = asking.map(|asking| subagent::asks(look, main, asking));
    // The pill stands over the end of the conversation, or over the last of these lines.
    let room = main.end_room(app.now);
    let (room, under_lines) = match main.has_lines_under() {
        false => (room, 0.0),
        true => (0.0, room),
    };
    col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .pr(8.0)
        .pb(8.0)
        .child(tabs_view::top(app, main, dark))
        .child(takes_files(
            col()
                .key("panel")
                .role("main")
                .grow(1.0)
                .min_h(0.0)
                .corners(tabs_view::corners(main))
                .fill(look.panel)
                .clip_rounded(12.0)
                .child(pane_view::room(main))
                .children(guest_share_view::mark(app, main, dark))
                .child(navigate_view::edge(main, navigate_view::TOP))
                .child(conversation(app, main, dark, room))
                .children(not_synced)
                .children(syncing.map(|line| {
                    over_the_end(line, (main.pill_room(app.now) - under_lines).max(0.0))
                }))
                .child(navigate_view::edge(main, navigate_view::BOTTOM))
                .children(navigate_view::overlays(app, main, dark, details))
                .children(asking)
                .child(el().w_full().h(under_lines).min_h(under_lines))
                .child(browser_float_view::under(under(
                    app, cx, main, dark, details, narrow,
                )))
                .child(browser_float_view::chat(look.column))
                .children(browser_float_view::view(
                    look,
                    main,
                    app.downloads.is_some(),
                ))
                .children(main.files_over_pane().then(|| drop_cover(look))),
            main,
        ))
}

/// What stands under the conversation: the message field, or for a subagent that takes no messages
/// the line that says so.
fn under(
    app: &App,
    cx: &pill_view::Frame,
    main: &Main,
    dark: bool,
    details: bool,
    narrow: bool,
) -> El {
    // There is nobody to write to in a thread the server no longer has.
    if is_gone(main) {
        return el();
    }
    let alone = main
        .thread_row()
        .and_then(|row| Some((row, row.runs_under.as_deref()?)));
    let Some((row, parent)) = alone else {
        return col()
            .child(pill_view::view(app, cx, main, dark))
            .child(composer::view(app, main, dark, details, narrow));
    };
    let look = app.look(dark);
    subagent::bar(
        look,
        main,
        row,
        main.thread(),
        app.now,
        Some(parent),
        narrow,
    )
}

/// The server no longer has the thread that is open.
fn is_gone(main: &Main) -> bool {
    main.thread_row().is_none() && main.thread().is_some_and(ThreadView::is_gone)
}

/// Files of the system's file manager dropped anywhere on a thread go to its message, as on the
/// field (`ChatView`'s drop handlers). Not on a thread that takes no messages.
fn takes_files(panel: El, main: &Main) -> El {
    let of_agent = { main.thread_row() }.is_some_and(|row| row.runs_under.is_some());
    if of_agent || is_gone(main) {
        return panel;
    }
    panel
        .on_drop_files(|app: &mut App, paths, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.attach_files(paths);
            }
        })
        // Also over the message field, which takes them itself.
        .on_drop_hover_within(|app: &mut App, over, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.hold_files_over_pane(over);
            }
        })
}

/// What a thread says while files are held over it (`WorkspaceFileDropOverlay`). It takes no press
/// and no drop itself.
fn drop_cover(look: &Look) -> El {
    let ink = look.kit.c.bg_accent;
    let words = row()
        .role("status")
        .gap(8.0)
        .items_center()
        .px(16.0)
        .py(10.0)
        .radius(20.0)
        .fill(look.panel.alpha(0.95))
        .border(1.0, ink.alpha(0.25))
        .box_shadow(look.raised_shadow)
        .child(icon(&icons::ATTACH, 16.0).color(ink))
        .child(text("Drop files to attach").font(SMALL).color(look.text));
    let frame = col()
        .key("file-drop")
        .w_full()
        .grow(1.0)
        .center()
        .radius(16.0)
        .fill(ink.alpha(0.035))
        .shape_with(move |size, _| {
            machines_map_view::dashed(size, 16.0, 2.0, ink.alpha(0.6), &[6.0, 4.0])
        })
        .child(words);
    col()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .padding(8.0)
        .inert()
        .child(frame)
}

fn entry_at(app: &App, pane: PaneId, index: usize) -> Option<&Entry> {
    app.main_with(pane)?.pane_ref(pane)?.rows.get(index)
}

/// `room`: what stays free at its end.
fn conversation(app: &App, main: &Main, dark: bool, room: f32) -> El {
    let look = app.look(dark);
    let thread = main.thread();
    // A message on its way is shown in a thread that is still loading.
    if thread.is_none() && main.rows.is_empty() {
        // Nothing for the moment in which a thread loads: a spinner would only flash.
        let words = match main.thread_id() {
            None if main.view.shell.loaded => "Choose a thread.",
            _ => "",
        };
        return bare(look, main, words, room);
    }
    // Without its messages only what went wrong can be shown.
    let problem = thread.filter(|thread| !thread.loaded);
    if let Some(problem) = problem.and_then(|thread| thread.problem.as_ref()) {
        return bare(look, main, problem, room);
    }
    if main.rows.is_empty() {
        return bare(
            look,
            main,
            "Nothing here yet. Write the first message.",
            room,
        );
    }
    // The setup of its worktree stands under the message that started the thread.
    let first_sent = main.rows.iter().position(
        |entry| matches!(&entry.row, Row::Item(item) if matches!(item.kind, Kind::User { .. })),
    );
    let pane = main.pane();
    let places = main.whole().places.clone();
    let closing = main.measure_closing(app.news.heard, app.still.get() || app.unseen);
    let version = look.versioned(broadcast_view::version(app, main.revision));
    let version = version.wrapping_add(closing.wrapping_mul(0xC2B2_AE3D_27D4_EB4F));
    let (of_key, of_row, of_height, of_seen) = (
        places.clone(),
        places.clone(),
        places.clone(),
        places.clone(),
    );
    let rows = col()
        .key("rows")
        .role("log")
        .label("Conversation")
        .w_full()
        .max_w(look.column + 2.0 * main.lane_pad())
        .px(main.lane_pad())
        .pb(16.0)
        // One selection across messages, as on a page.
        .one_selection("rows")
        .on_selection_change(crate::quotes_view::selected)
        .growth(GrowthSpec::default())
        .virtual_rows(
            places.count(),
            80.0,
            move |app: &App, place| {
                let entry = entry_at(app, pane, of_key.rows(place).start);
                entry.map_or("".into(), |entry| group_box::place_key(&entry.row))
            },
            broadcast_view::rows(move |app: &App, place| {
                let rows = of_row.rows(place);
                let row = |main: &Main| {
                    let steps = main.rows.get(rows.clone()).unwrap_or_default();
                    let Some(Row::Member(_)) = steps.first().map(|entry| &entry.row) else {
                        return row_at(app, main, dark, rows.start, first_sent);
                    };
                    let keys: Vec<&str> = steps.iter().map(|entry| entry.row.key()).collect();
                    let head = rows.start.checked_sub(1).and_then(|at| main.rows.get(at));
                    let live = head.is_some_and(|head| matches!(head.row, Row::Live { .. }));
                    let lines = Lines {
                        key: move |app: &App, index| {
                            let entry = entry_at(app, pane, index);
                            entry.map_or_else(String::new, |entry| entry.row.key().to_owned())
                        },
                        draw: move |app: &App, index| {
                            let row = |main: &Main| row_at(app, main, dark, index, first_sent);
                            app.drawn_pane(pane, row).unwrap_or_else(el)
                        },
                        version,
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
        .virtual_rows_version(version)
        .virtual_row_estimates(move |app: &App, place| {
            let rows = of_height.rows(place);
            let entry = entry_at(app, pane, rows.start)?;
            Some(match entry.row {
                Row::Member(_) => group_box::estimate(rows.len()),
                Row::Item(ref item) if let Kind::Page(page) = &item.kind => {
                    let main = app.main_with(pane)?;
                    let spot = crate::app::html::Spot {
                        pane,
                        place: crate::app::html::Place::Conversation,
                    };
                    own_page_view::room(app.look(dark), page, &main.html, spot) + 12.0
                }
                _ => estimate(&entry.row),
            })
        })
        .on_visible_rows(move |app: &mut App, visible| {
            let (now, first) = (app.time(), visible.start == 0 && !visible.is_empty());
            { app.main_with_mut(pane) }
                .and_then(|main| main.in_pane(pane, |main| main.first_in_sight(first, now)))
                .unwrap_or(false)
        })
        .visible_rows_inset(navigate_view::INSET, 0.0)
        .on_visible_rows_detail(move |app: &mut App, seen| {
            navigate_view::seen(app, pane, of_seen.seen(seen))
        });
    let spot = Spot {
        pane,
        timeline: main.scroll_key(),
        thread: main.thread_id().unwrap_or_default().to_owned(),
        place: None,
    };
    let (laid, read) = (spot.clone(), spot.clone());
    col()
        .key(SCROLL)
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .scroll(ScrollSpec { stick_bottom: true })
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            navigate_view::laid_out(app, rect);
            if let Some(main) = app.main_with_mut(pane) {
                main.lines.stands(tx, &laid, rect);
            }
        })
        .on_at_bottom_if(move |app: &mut App, end| navigate_view::at_end(app, pane, end))
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            let by_hand = matches!(at.source, ScrollSource::Direct | ScrollSource::Momentum);
            let news = by_hand
                && app
                    .main_mut()
                    .is_some_and(|main| main.scrolled_by_hand(pane));
            let now = app.time();
            if by_hand && let Some(main) = app.main_with_mut(pane) {
                main.players_wait(now);
            }
            let reads = { app.main_with_mut(pane) }
                .and_then(|main| main.in_pane(pane, |main| main.reads_on(&at, by_hand)));
            let left = by_hand && { app.main_with_mut(pane) }
                .and_then(|main| main.in_pane(pane, |main| main.leaves_lent(&at, tx)))
                .unwrap_or(false);
            // A hand takes it from a glide, which was as good as the end until then.
            let left = left
                || by_hand && { app.main_with_mut(pane) }.is_some_and(|main| {
                    main.in_pane(pane, |main| {
                        let glided = main.glides_to_end();
                        glided && main.sees_end(at.max[1] - at.offset[1] <= 1.0)
                    })
                    .unwrap_or(false)
                });
            let filled = { app.main_with_mut(pane) }
                .and_then(|main| main.in_pane(pane, |main| main.fills_room(&at, tx)))
                .unwrap_or(false);
            // Before its words are noted: one who was at the end goes there, and not back to them.
            let lost = { app.main_with_mut(pane) }.and_then(|main| {
                main.in_pane(pane, |main| {
                    main.lost_end(&at, by_hand).then(|| main.scroll_key())
                })
            });
            let lost = lost.flatten();
            if let Some(main) = app.main_with_mut(pane) {
                let rests = lost.is_none() && matches!(reads, Some(Some(_)));
                main.lines.moved(tx, &read, &at, rests);
            }
            if let Some((rows, thread)) = reads.flatten() {
                tx.read_anchors(rows, reading_place::ROWS, move |app: &mut App, rows, tx| {
                    if let Some(main) = app.main_with_mut(pane) {
                        main.readings.keep(thread, rows);
                    }
                    tx.live_only();
                });
            }
            let quote = { app.main_with_mut(pane) }
                .is_some_and(|main| main.quote_scrolled(at.offset[1], now));
            // The pictures ahead are others now, and mostly nothing looks around after a scroll.
            let on = { app.main_with_mut(pane) }.and_then(|main| {
                main.in_pane(pane, |main| {
                    let began = main.pictures_scrolled(&at, by_hand, now);
                    began || main.sees_other_rows()
                })
            });
            if on.unwrap_or(false) {
                tx.request_poll();
            }
            if quote {
                tx.wake_at_unix_key(quotes::WAKE, now + quotes::SCROLL_RESTS);
            }
            if let Some(main) = app.main_with_mut(pane) {
                main.in_pane(pane, |main| main.earlier_near(&at, by_hand, now));
            }
            if let Some(timeline) = lost {
                // Else its rows would glide there, with the last of them out of sight meanwhile.
                tx.instant();
                tx.scroll_to_bottom_instant(timeline);
            } else if !news && !quote && !left && !filled {
                tx.live_only();
            }
        })
        // While the room of its pages is not known it is as if it still loaded.
        .opacity(if main.is_veiled() { 0.0 } else { 1.0 })
        .children(delegated(app, main, dark))
        .child(own_page_view::lane(
            look,
            main,
            dark,
            page_lane(main, look.column).map(|(_, wide)| wide),
        ))
        .child(rows)
        .children(put_away(app, main, dark))
        .children(guest_share_view::waiting(look, main))
        .children(folder_is_gone(look, main))
        .child(el().key(END).w_full().h(room).min_h(room))
        .children(line_stays::mark(spot))
}

/// A conversation without rows. That its folder is gone holds messages back here too, and a guest
/// can write the first one, which may be longer than the pane. `room` as in [`conversation`].
fn bare(look: &Look, main: &Main, words: &str, room: f32) -> El {
    let hint = hint(look, words);
    let Some(guest) = guest_share_view::waiting(look, main) else {
        let Some(missing) = missing_folder_view::view(look, main) else {
            return hint;
        };
        let both = col().grow(1.0).min_h(0.0).items_center();
        return both.child(hint).child(missing);
    };
    let pane = main.pane();
    col()
        .key(SCROLL)
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .scroll(ScrollSpec { stick_bottom: true })
        .on_layout(navigate_view::laid_out)
        .on_at_bottom_if(move |app: &mut App, end| navigate_view::at_end(app, pane, end))
        .child(hint)
        .child(guest)
        .children(folder_is_gone(look, main))
        .child(el().w_full().h(room).min_h(room))
}

/// Below the messages of a guest that wait.
fn folder_is_gone(look: &Look, main: &Main) -> Option<El> {
    let missing = missing_folder_view::view(look, main)?;
    Some(guest_share_view::measured(missing, main, MISSING))
}

/// Over the first message of a subagent's thread: whose it is, and the way there. A parent on another
/// machine can be opened where this app has that machine (`TimelineSystemDivider`).
fn delegated(app: &App, main: &Main, dark: bool) -> Option<El> {
    if let Some((parent, title)) = main.parent_agent() {
        let pane = main.pane();
        let line = subagent_of(app, title, dark);
        let line = opens_parent(app, line, dark).on_press(move |app: &mut App| {
            if let Some(main) = app.main_with_mut(pane) {
                main.in_pane(pane, |main| main.open_thread(&parent));
            }
        });
        return Some(over_the_first(app, main, dark, line));
    }
    let parent = app.delegator(main)?;
    let named = match &parent.on {
        Some(on) => format!("{} on {on}", parent.title),
        None => parent.title.clone(),
    };
    let line = subagent_of(app, named, dark);
    let line = match parent.paired {
        true => opens_parent(app, line, dark).on_press(move |app: &mut App, tx: &mut Tx| {
            app.open_delegator(tx, &parent.machine, &parent.thread);
        }),
        false => line.role("note"),
    };
    Some(over_the_first(app, main, dark, line))
}

fn subagent_of(app: &App, named: String, dark: bool) -> El {
    let look = app.look(dark);
    rows::work_line(&icons::AGENT, look.muted)
        .key("subagent-of")
        .label(format!("Subagent of {named}"))
        .child(text("Subagent of").font(WORK).color(look.muted))
        .child(
            text(named)
                .font(WORK)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
}

fn opens_parent(app: &App, line: El, dark: bool) -> El {
    line.role("button")
        .focusable(true)
        .help("Open parent thread")
        .hover_fill(app.look(dark).hover)
}

fn over_the_first(app: &App, main: &Main, dark: bool, line: El) -> El {
    col()
        .key("delegated")
        .w_full()
        .max_w(app.look(dark).column + 2.0 * main.lane_pad())
        .px(main.lane_pad())
        .pt(8.0)
        .pb(8.0)
        .child(line)
}

/// Under the last message of a thread that is put away: that it is, and the way back. Under one
/// whose snooze is over: that it woke, until the user has seen that (`ThreadStatusLine.tsx`).
fn put_away(app: &App, main: &Main, dark: bool) -> Option<El> {
    let thread = main.thread_row()?;
    let asleep = (thread.snooze.as_ref()).filter(|snooze| snooze.until > app.now);
    // `does`: what the button does to the thread; none dismisses the wake.
    let (sign, words, action, does) = if let Some(snooze) = asleep {
        // Where the notice of a usage limit holds the snooze, it says so and offers "Wake now".
        let limit = main.limit_line(app.now).and_then(|line| line.snooze);
        if limit.is_some_and(|choice| !choice.value) {
            return None;
        }
        let words = match wake_label(snooze.until, app.now).as_str() {
            "∞" => "Snoozed".to_owned(),
            left => format!("Snoozed, {left} left"),
        };
        (&icons::ALARM, words, "Wake now", Some(RowAction::Wake))
    } else if thread.settled {
        let at = thread.settled_at.as_deref();
        let words = match at.map(|at| ago(at, app.now)) {
            Some(ago) if !ago.is_empty() => format!("Settled {ago}"),
            _ => "Settled".to_owned(),
        };
        (
            &icons::CIRCLE_CHECK,
            words,
            "Un-settle",
            Some(RowAction::Unsettle),
        )
    } else if glance::woke(thread) && !main.is_dismissed(thread) {
        let words = "Woke from snooze".to_owned();
        (&icons::ALARM, words, "Dismiss", None)
    } else {
        return None;
    };
    let busy = does.filter(|does| main.is_press_under_way(&thread.id, *does));
    let action = match busy {
        Some(RowAction::Wake) => "Waking...",
        Some(_) => "Un-settling...",
        None => action,
    };
    let look = app.look(dark);
    let (pane, id) = (main.pane(), thread.id.clone());
    let button = pressed_words::act(action)
        .unavailable(busy.is_some())
        .build(look.paint())
        .key("put-away-back")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_with_mut(pane) {
                match does {
                    Some(does) => main.press_put_away(&id, does),
                    None => main.dismiss_woke(&id),
                }
            }
        });
    let line = row()
        .key("put-away")
        .role("status")
        .label(words.clone())
        .w_full()
        .max_w(look.column + 2.0 * main.lane_pad())
        .px(main.lane_pad() + 4.0)
        .pb(8.0)
        .gap(6.0)
        .items_center()
        .child(icon(sign, 14.0).color(look.muted))
        .child(text(words).font(TINY).color(look.muted).truncate())
        .child(button);
    Some(line)
}

/// One row, when it is scrolled to.
pub(crate) fn row_at(
    app: &App,
    main: &Main,
    dark: bool,
    index: usize,
    first_sent: Option<usize>,
) -> El {
    let Some(entry) = main.rows.get(index) else {
        return el();
    };
    let next = main.rows.get(index + 1).map(|next| &next.row);
    let tight = next.is_some_and(|next| match next {
        // An approval's card brings its own room.
        Row::Item(item) => {
            rows::is_step(item)
                || matches!(
                    item.kind,
                    Kind::Approval(_) | Kind::Secret(_) | Kind::Handoff(_) | Kind::Link(_)
                )
        }
        Row::Group { .. } | Row::Live { .. } | Row::Thinking { .. } => true,
        _ => false,
    });
    let around = match &entry.row {
        Row::Item(item) => match &item.kind {
            Kind::Handoff(asked) => crate::app::handoff_request::around(app, main, &item.id, asked),
            _ => Default::default(),
        },
        _ => Default::default(),
    };
    let of_a_run = match &entry.row {
        Row::Item(item) => matches!(item.kind, Kind::Error(_)),
        Row::Fold { turn, .. } => turn.is_some(),
        _ => false,
    };
    let error = match of_a_run {
        true => main.error_place(entry.row.key()),
        false => Default::default(),
    };
    let shown = Shown {
        look: app.look(dark),
        open: main.open.contains(entry.row.key()),
        now: app.now,
        aside: &entry.aside,
        root: main.thread_row().map(|row| &*row.root),
        tight,
        pill: main.pill_tells(),
        pictures: main.sent_pictures(),
        code: &main.code_blocks,
        pane: main.pane(),
        secrets: &main.secrets,
        handoffs: &main.handoff_cards,
        around: &around,
        link_cards: &main.link_cards,
        machines: &app.machines.known,
        links: main,
        beside: None,
        error: error.clone(),
        html: &main.html,
        apps: &main.mcp_frame,
        dark,
        place: crate::app::html::Place::Conversation,
    };
    // The row of a running turn counts seconds.
    let now = (matches!(entry.row, Row::Working { paused: None, .. }) || entry.counts_seconds())
        .then_some(app.now / 1_000);
    let drawn = (
        main.pictures_arrived(),
        main.code_blocks.version(),
        main.viewer_version(None),
        main.links.stamp(entry.row.key()),
        main.details.get(entry.row.key()).copied(),
        main.tall.get(entry.row.key()).copied(),
        main.html.version,
        // What a row asks for is named by its pane.
        main.pane(),
        main.sent_players_drawn(),
    );
    let plays = media::may_play(&entry.row).then(|| main.players_version());
    let lane = preview_lane(main, &entry.row, shown.look.column);
    let subagent = match &entry.row {
        Row::Item(item) | Row::Member(item) => match &item.kind {
            Kind::Agent(agent) => agent.thread.as_deref(),
            Kind::Wake(wake) => {
                (wake.report.as_ref()).and_then(|report| report.agent.thread.as_deref())
            }
            _ => None,
        },
        _ => None,
    };
    let beside = subagent.is_some_and(|thread| main.subagent_is_shown(thread));
    let written = talia_native_client::time::hour12();
    let deps = (
        entry.version,
        (dark, shown.look.math, shown.look.stamp, written),
        now,
        (tight, shown.pill, beside),
        (
            drawn,
            around.clone(),
            lane.map(|(x, w)| (x.to_bits(), w.to_bits())),
            plays,
        ),
    );
    let card = (first_sent == Some(index))
        .then(|| main.setup_card())
        .flatten();
    let closing = main.closing_moves(index);
    // Versions count by themselves in each server's thread.
    let found = (main.found_row() == Some(entry.row.key())).then(|| main.found_light());
    // The find in the thread marks its words, and the hit it is at.
    let marks = main.find_marks(None, entry.row.key());
    let heads = rows::heads(main.rows.iter().take(index + 1).map(|entry| &entry.row));
    let deps = (
        (app.place(), heads),
        deps,
        card.map(|(_, watch)| (watch.revision, app.now / 1_000)),
        found,
        marks,
        // Moves when an equation the row drew as words has been typeset.
        rune_kit::math::version(entry.row.key()),
        broadcast_view::on(app),
        // The buttons of an approval's card are greyed without a connection.
        (error, main.no_answer_now().is_some()),
        closing.as_ref().map(|(number, _)| *number),
    );
    memo(entry.row.key(), deps, || {
        rune_kit::math::collect(entry.row.key(), || {
            let row = rows::view(&entry.row, &shown);
            let row = match found {
                Some(light) => find_view::mark(shown.look, row, light),
                None => row,
            };
            // With and without the card: its coming must not move the message's buttons.
            let card = card
                .map(|(setup, watch)| setup_card::view(shown.look, setup, &watch.open, app.now));
            let row = col().child(row).children(card);
            let row = match &closing {
                Some((_, moves)) => row.live_offset(moves),
                None => row,
            };
            // A page may be wider than the messages, which stay where they are.
            let row = match lane {
                Some((offset, width)) => row.w(width).ml(offset),
                None => row,
            };
            // It is built when it is scrolled to, so the walk over the pane misses it.
            let row = broadcast_view::shown(app, pane_view::own(main.pane(), row));
            if heads { row.no_scroll_anchor() } else { row }
        })
    })
}

/// Where a row of an HTML preview lies when "HTML preview width" lets it be wider than the
/// messages. A browser or device that floats over the conversation keeps it at their width.
fn preview_lane(main: &Main, row: &Row, column: f32) -> Option<(f32, f32)> {
    let page = matches!(row, Row::Item(item) if matches!(item.kind, Kind::Page(_)));
    if page { page_lane(main, column) } else { None }
}

/// Where all pages of a conversation lie that may be wider than the messages.
fn page_lane(main: &Main, column: f32) -> Option<(f32, f32)> {
    if main.floating_tab().is_some() || main.floating_device().is_some() {
        return None;
    }
    let widest = appearance::html_preview_width(main.device())?
        .points()
        .unwrap_or(f32::MAX);
    appearance::preview_lane(main.navigate.size.0, column, widest, COLUMN_PAD)
}

/// The height of a row that was never drawn, so that the scroll bar does not jump much.
pub(crate) fn estimate(row: &Row) -> f32 {
    let lines = |text: &str, wide: usize| {
        let lines: usize = text.lines().map(|line| line.len() / wide + 1).sum();
        f32::from(u16::try_from(lines).unwrap_or(u16::MAX))
    };
    match row {
        Row::Member(_) => 28.0,
        Row::Viewed { .. } => 176.0,
        Row::Group { .. } | Row::Thinking { .. } => 36.0,
        Row::Item(item) => match &item.kind {
            Kind::User {
                text, attachments, ..
            } => {
                let media = if attachments.is_empty() { 0.0 } else { 200.0 };
                lines(text, 75) * 22.0 + 68.0 + media
            }
            Kind::Assistant { text, .. } | Kind::Plan { text, .. } | Kind::SentMessage(text) => {
                lines(text, 95) * 26.0 + 12.0
            }
            Kind::Page(page) => f32::from(u16::try_from(page.height).unwrap_or(u16::MAX)) + 12.0,
            Kind::HomeWidget => 70.0,
            // As tall as an app stands before it says.
            Kind::App(_) => 360.0,
            _ => 32.0,
        },
        Row::Answer(item) => match &item.kind {
            Kind::Assistant { text, .. } => lines(text, 95) * 26.0 + 50.0,
            _ => 44.0,
        },
        _ => 44.0,
    }
}

/// Above the message field while the stream of what is shown has failed and is asked for again.
pub(crate) fn not_synced(look: &Look) -> El {
    let words = "Could not sync messages";
    row()
        .key("sync-failed")
        .role("alert")
        .label(words)
        .justify_center()
        .px(COLUMN_PAD)
        .py(4.0)
        .child(text(words).font(SMALL).color(look.failed))
}

/// How high the line is that says that the messages are still coming.
const SYNCING: f32 = 22.0;

/// Over the last of the conversation's room, in which the web app has it too (`footerStatus`): it
/// comes and goes with every thread that is opened, and what is read stays where it is. `room` is
/// what the pill takes under it.
fn over_the_end(line: El, room: f32) -> El {
    let line = row().w_full().h(SYNCING).justify_center().child(line);
    el().key("sync-place")
        .w_full()
        .h(0.0)
        .min_h(0.0)
        .child(line.absolute(0.0, -SYNCING - room).inert())
}

/// At the end of the conversation while the messages are still coming (`ThreadSyncStatus`).
fn syncing(look: &Look, words: &'static str) -> El {
    row()
        .key("sync-waiting")
        .role("status")
        .label(words)
        .h(SYNCING)
        .items_center()
        .gap(6.0)
        .px(8.0)
        .radius(6.0)
        .fill(look.panel)
        .child(icon(&icons::SYNC, 14.0).color(look.muted))
        .child(text(words).font(SMALL).color(look.muted))
}

fn hint(look: &Look, words: &str) -> El {
    col()
        .key("hint")
        .grow(1.0)
        .center()
        .px(COLUMN_PAD)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}
