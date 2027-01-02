//! Side chats: the card's list of those the open thread has, and one of them in a tab
//! with its own field (`SideThreadPane`), which also shows a subagent.

use std::rc::Rc;

use rune::{
    ClipboardContent, Color, El, GrowthSpec, Icon, KeyEvent, PointerPress, ScrollPos, ScrollSource,
    ScrollSpec, Transition, Tx, col, el, icon, memo, row, text,
};
use rune_kit::TextArea;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::{GONE, Kind};
use talia_native_client::timeline::Row;
use talia_native_parts::button::{Button, IconButton, Variant};
use talia_native_parts::wait::after_a_moment;

use crate::app::forks::{Chat, SideLine};
use crate::app::navigate::near_end;
use crate::app::pasted::Place;
use crate::app::{App, Main, handoff_request};
use crate::broadcast_view;
use crate::browse_view::TreeDrag;
use crate::details_card_view;
use crate::group_box::{self, Lines, Places};
use crate::line_stays::{self, Spot};
use crate::look::{COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::opened::opened_in_pane;
use crate::prose::Prose as _;
use crate::rows::{self, Shown};
use crate::select_all::SelectAll as _;
use crate::thread_pulls_view::PullDrag;
use crate::{
    attachments, choose, composer, icons, link_card, media, mentions, navigate_view, pane_view,
    pasted_view, queue_view, secret_card, thread,
};

mod agent;
mod ask;

/// The key of a side chat's field, before its thread.
pub(crate) const SIDE_FIELD: &str = "side-field-";

/// The key of a side chat's pane, before the thread.
pub(crate) const SIDE_PANE: &str = "side-pane-";

/// The keys down to what scrolls of a side chat's conversation.
pub(crate) fn timeline(main: &Main, thread: &str) -> String {
    format!("side-timeline-{thread}:{}", main.place())
}

/// How far the web app keeps the side chat's words and field from the panel's sides.
const INSET: f32 = 2.0 * COLUMN_PAD;

/// The card's "Side chats", which a thread without them does not have.
pub fn section(look: &Look, main: &Main) -> Option<El> {
    let lines = main.side_chats();
    if lines.is_empty() {
        return None;
    }
    let running = lines.iter().filter(|line| line.running).count();
    let summary = match running {
        0 => String::new(),
        running => format!("{running} running"),
    };
    let rows = lines.into_iter().map(|line| entry(look, line)).collect();
    Some(details_card_view::section(
        look,
        main,
        "Side chats",
        summary,
        None,
        rows,
    ))
}

fn entry(look: &Look, line: SideLine) -> El {
    let thread = line.thread.clone();
    let second = format!("Side chat  {}", line.model);
    row()
        .key(format!("side-{}", line.thread))
        .role("button")
        .focusable(true)
        .label(line.title.clone())
        .help("Open side chat")
        .h(42.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .on_secondary_press(crate::small_menu_view::side(&thread))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_related(&thread);
            }
        })
        .child(icon(&icons::MESSAGES, 14.0).color(look.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(line.title)
                        .font(SMALL_MEDIUM)
                        .color(look.title)
                        .truncate(),
                )
                .child(text(second).font(TINY).color(look.muted).truncate()),
        )
        .children(
            line.running
                .then(|| icon(&icons::RUNNING, 12.0).color(look.muted)),
        )
}

/// What a pane that reads another thread calls itself.
struct Words {
    group: &'static str,
    log: &'static str,
    gone: &'static str,
    /// Said until there is something to read; a side chat is empty until then.
    loading: Option<&'static str>,
    above: Above,
}

/// What stands over the conversation.
enum Above {
    /// Whose side chat it is, and the question before it is deleted.
    Side,
    /// What the subagent is at, and what can be done with it.
    Agent,
    Nothing,
}

const SIDE: Words = Words {
    group: "Side chat",
    log: "Side chat conversation",
    gone: "This side chat was deleted.",
    loading: None,
    above: Above::Side,
};

const SUBAGENT: Words = Words {
    group: "Subagent",
    log: "Subagent conversation",
    gone: GONE,
    loading: None,
    above: Above::Agent,
};

const THREAD: Words = Words {
    group: "Thread",
    log: "Conversation of the thread",
    gone: "This thread is no longer there.",
    loading: Some("Loading the thread…"),
    above: Above::Nothing,
};

/// In a narrower tab the branch and the effort under the field are signs only.
const NARROW: f32 = 440.0;

/// The tab of the side chat or subagent `thread`, in a pane `wide` points across.
pub fn pane(app: &App, main: &Main, dark: bool, thread: &str, wide: f32) -> El {
    let words = if main.side_is_agent(thread) {
        &SUBAGENT
    } else {
        &SIDE
    };
    read(app, main, dark, thread, words, wide)
}

/// Any thread beside something else, `wide` points across, read and written to as a side chat is
/// (`WorkflowThreadPane`). One its provider runs takes no messages.
pub fn beside(app: &App, main: &Main, dark: bool, thread: &str, wide: f32) -> El {
    read(app, main, dark, thread, &THREAD, wide)
}

fn read(app: &App, main: &Main, dark: bool, thread: &str, words: &Words, wide: f32) -> El {
    let look = app.look(dark);
    let within = thread.to_owned();
    let frame = col()
        .key(format!("{SIDE_PANE}{thread}"))
        .role("group")
        .label(words.group)
        .on_focus_within_change(move |app: &mut App, inside: bool, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.side_keyboard(&within, inside, tx);
            }
        })
        .grow(1.0)
        .min_h(0.0)
        .child(
            el().key(pane_view::way_back(main, ROOM))
                .absolute(0.0, 0.0)
                .w_full()
                .h_full(),
        );
    let row = main.view.shell.thread(thread);
    if main.side_is_gone(thread) {
        return frame.child(hint(look, words.gone));
    }
    let Some(chat) = main.side_chat(thread) else {
        return frame.children(
            { words.loading }.map(|words| after_a_moment("side-loading", hint(look, words))),
        );
    };
    let read = if let Some(problem) = chat.problem().filter(|_| !chat.loaded()) {
        hint(look, problem)
    } else {
        conversation(main, look, dark, chat, thread, words.log)
    };
    let above = match words.above {
        Above::Side => Some(
            col()
                .children(question(look, main, thread))
                .child(context(look, main)),
        ),
        Above::Agent => Some(agent::header(app, main, dark, thread)),
        Above::Nothing => None,
    };
    // A subagent of the agent's own program takes no messages.
    let writes =
        row.is_none_or(|row| row.runs_under.is_none()) || matches!(words.above, Above::Side);
    let under = match (row.filter(|row| row.runs_under.is_some()), &words.above) {
        (None, _) | (_, Above::Side) => Some(writing(app, look, main, chat, thread, wide < NARROW)),
        (Some(row), Above::Agent) => Some(agent::read_only(look, main, row, app.now)),
        (Some(_), Above::Nothing) => None,
    };
    frame
        .children(above.map(|above| above.key("side-above")))
        .child(navigate_view::side_edge(main, thread))
        .child(read)
        .children(navigate_view::side_bar(look, main, thread, wide))
        .children((chat.problem().is_some() && chat.loaded()).then(|| thread::not_synced(look)))
        .children(ask::card(look, main, thread, [app.in_field, writes]))
        .children(asked_for(app, look, main, chat, thread))
        // As over the thread's field: what waits, the files of the one that is edited, and what is
        // added. Where nothing can be written nothing can wait.
        .children(
            { queue_view::beside(look, main, thread, wide, wide - 2.0 * INSET) }
                .filter(|_| writes)
                .map(|queue| queue.mx(INSET)),
        )
        .children(attachments::kept(look, main, Some(thread)).map(|kept| kept.mx(INSET)))
        .children(
            attachments::low(look, main, &main.side_files(thread)).map(|strip| strip.mx(INSET)),
        )
        // Keys that were pasted into the field wait above it.
        .children(pasted_view::view(look, main, &Place::side(thread)).map(|keys| keys.px(INSET)))
        .children(under)
}

/// The cards of this thread that ask for a secret or a link, above its field.
fn asked_for(app: &App, look: &Look, main: &Main, chat: &Chat, thread: &str) -> Option<El> {
    if !main.writes_beside(thread) {
        return None;
    }
    let items = chat.view().into_iter().flat_map(|view| view.items.iter());
    let cards = items.filter_map(|item| {
        secret_card::above(main, item, look, false)
            .or_else(|| link_card::above(app, main, item, look, false))
            .map(|card| {
                col()
                    .key(format!("asked:{}", item.id))
                    .px(INSET)
                    .child(card)
            })
    });
    let cards: Vec<El> = cards.collect();
    // In a low pane they scroll, and the field stays.
    (!cards.is_empty()).then(|| {
        col()
            .key("side-asked")
            .max_h(CARDS_HIGH)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .children(cards)
    })
}

/// The cards over a side chat's field are no higher than this.
const CARDS_HIGH: f32 = 320.0;

/// The field, and under it what the next message goes with: the composer's own line and lists.
fn writing(app: &App, look: &Look, main: &Main, chat: &Chat, thread: &str, narrow: bool) -> El {
    let before = pane_view::way_back(main, &format!("side-lists:{thread}"));
    let list = choose::menu(look, main, app.now, before.clone(), false)
        .filter(|_| main.menu_of() == Some(thread));
    col()
        .key("side-writing")
        .pb(6.0)
        .child(el().key(before))
        .child(field(look, main, chat, thread, app.dragging.path))
        // Before the line, whose other buttons stay over what closes a list. The line has a key, so
        // that its buttons keep their place, and the keyboard, when a list comes or goes.
        .children(list.into_iter().flatten())
        .child(
            choose::line(look, main, Some(thread), true, narrow)
                .key("side-line")
                .mx(INSET),
        )
        .children(main.suggestions_in(Some(thread)).map(|shown| {
            let (over, room) = (
                pane_view::way_back(main, WRITTEN),
                pane_view::way_back(main, ROOM),
            );
            mentions::view(look, main, &shown, over, room)
        }))
        .on_key(choose::key)
}

/// Whose side chat this is, above what was said in it.
fn context(look: &Look, main: &Main) -> El {
    let title = main.thread_row().map_or("", |row| row.title.as_str());
    row()
        .key("side-context")
        .px(INSET)
        .py(8.0)
        .gap(4.0)
        .items_center()
        .child(text("Context from").font(TINY).color(look.muted))
        .child(
            text(title)
                .font(TINY)
                .color(look.muted)
                .min_w(0.0)
                .truncate(),
        )
        .child(el().grow(1.0))
        .children(reconnecting(look, main))
}

/// That there is no connection, in a line that is there already: in a narrow window the chat lies
/// over the thread with its notice.
pub(crate) fn reconnecting(look: &Look, main: &Main) -> Option<El> {
    let said = main.connection_banner()?;
    let words = match said.blocked {
        true => "Offline",
        false => "Reconnecting",
    };
    Some(
        row()
            .key("side-away")
            .role("note")
            .label(said.title.as_str())
            .help(said.title.as_str())
            .shrink_by(0.0)
            .gap(4.0)
            .items_center()
            .child(icon(&icons::CLOUD, 12.0).color(look.waiting))
            .child(text(words).font(TINY).color(look.muted)),
    )
}

/// Whether to delete the side chat, while that is asked.
fn question(look: &Look, main: &Main, thread: &str) -> Option<El> {
    if main.side_deleting(thread) {
        let said = text("Deleting side chat…").font(SMALL).color(look.muted);
        let line = row().key("side-deleting").role("status").px(INSET).pt(8.0);
        return Some(line.child(said));
    }
    if main.side_delete_asked() != Some(thread) {
        return None;
    }
    let title = { main.view.shell.thread(thread) }.map_or("", |row| row.title.as_str());
    let words =
        format!("Delete side chat \"{title}\"? This permanently clears its conversation history.");
    let asked = text(words).font(SMALL).color(look.text).wrap().grow(1.0);
    let keep = Button::new("Cancel")
        .variant(Variant::Secondary)
        .build(look.paint())
        .key("keep-side")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_side();
            }
        });
    let delete = Button::new("Delete")
        .variant(Variant::DestructiveOutline)
        .build(look.paint())
        .key("delete-side-confirm")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.delete_side();
            }
        });
    let line = row()
        .key("side-delete-question")
        .px(INSET)
        .pt(8.0)
        .gap(6.0)
        .items_center()
        // Escape says no, wherever the keyboard is, and the turn goes on.
        .on_escape(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.keep_side();
            }
        });
    // It has the keyboard, so that a second press of the key that asked says no.
    let keep = opened_in_pane(keep.press_on_return(), "keep-side");
    Some(line.child(asked).child(keep).child(delete))
}

/// What can be done with the side chat as a whole, at the end of its pane's row of tabs.
pub fn actions(look: &Look, main: &Main, thread: &str) -> El {
    let going = main.side_deleting(thread);
    let can = !going && main.side_written(thread);
    let adds = thread.to_owned();
    let added = sign("Add to chat", &icons::MESSAGE_PLUS)
        .help(if can {
            "Adds this side chat to the main thread's next message."
        } else {
            "Available after the first message."
        })
        .unavailable(!can)
        .build(look.paint())
        .key("add-to-chat");
    let added = if can {
        added.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.add_to_chat(&adds);
            }
        })
    } else {
        added
    };
    let deletes = thread.to_owned();
    let delete = sign("Delete side chat", &icons::TRASH)
        .help("Delete side chat")
        .unavailable(going)
        .build(look.paint())
        .key("delete-side");
    let delete = if going {
        delete
    } else {
        delete.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.ask_delete_side(&deletes);
            }
        })
    };
    row()
        .key("side-actions")
        .grow(1.0)
        .justify_end()
        .mb(4.0)
        .gap(4.0)
        .child(added)
        .child(delete)
}

/// A button of a sign alone.
pub(super) fn sign(name: &str, icon_of: &'static Icon) -> IconButton {
    IconButton::new(icon_of, name)
        .variant(Variant::GhostMuted)
        .icon_size(14.0)
}

fn hint(look: &Look, words: &str) -> El {
    col()
        .key("hint")
        .grow(1.0)
        .center()
        .px(COLUMN_PAD)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn conversation(
    main: &Main,
    look: &Look,
    dark: bool,
    chat: &Chat,
    thread: &str,
    label: &str,
) -> El {
    let (of_key, of_row, of_height) = (thread.to_owned(), thread.to_owned(), thread.to_owned());
    let (pane, revision) = (main.pane(), main.side_revision());
    let places = Places::of(chat.rows.iter());
    let (key_at, row_at, seen_at) = (places.clone(), places.clone(), places.clone());
    let (of_end, of_seen) = (thread.to_owned(), thread.to_owned());
    let count = places.count();
    let version = look.versioned(broadcast_view::of_main(
        main,
        revision
            .wrapping_mul(1_000_003)
            .wrapping_add(main.viewer_version(Some(thread))),
    ));
    let rows = col()
        .key("rows")
        .role("log")
        .label(label.to_owned())
        .w_full()
        .px(INSET)
        .pb(16.0)
        .one_selection("rows")
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            80.0,
            move |app: &App, place| {
                let chat = { app.main_with(pane) }.and_then(|main| main.side_chat(&of_key));
                let row = chat.and_then(|chat| chat.rows.get(key_at.rows(place).start));
                row.map_or("".into(), group_box::place_key)
            },
            broadcast_view::rows(move |app: &App, place| {
                let rows = row_at.rows(place);
                let row = |main: &Main| {
                    let steps = { main.side_chat(&of_row) }
                        .and_then(|chat| Some((chat, chat.rows.get(rows.clone())?)))
                        .filter(|(_, steps)| matches!(steps.first(), Some(Row::Member(_))));
                    let Some((chat, steps)) = steps else {
                        return side_row(app, main, &of_row, rows.start, revision, dark);
                    };
                    let keys: Vec<&str> = steps.iter().map(Row::key).collect();
                    let head = rows.start.checked_sub(1).and_then(|at| chat.rows.get(at));
                    let live = matches!(head, Some(Row::Live { .. }));
                    let (of_key, of_row) = (of_row.clone(), of_row.clone());
                    let lines = Lines {
                        key: move |app: &App, index| {
                            let chat =
                                { app.main_with(pane) }.and_then(|main| main.side_chat(&of_key));
                            let row = chat.and_then(|chat| chat.rows.get(index));
                            row.map_or_else(String::new, |row: &Row| row.key().to_owned())
                        },
                        draw: broadcast_view::rows(move |app: &App, index| {
                            let row =
                                |main: &Main| side_row(app, main, &of_row, index, revision, dark);
                            app.drawn_pane(pane, row).unwrap_or_else(el)
                        }),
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
            let rows = places.rows(place);
            let chat = app.main_with(pane)?.side_chat(&of_height)?;
            Some(match chat.rows.get(rows.start)? {
                Row::Member(_) => group_box::estimate(rows.len()),
                row => thread::estimate(row),
            })
        })
        .visible_rows_inset(navigate_view::INSET, 0.0)
        .on_visible_rows_detail(move |app: &mut App, seen| {
            navigate_view::side_seen(app, pane, &of_seen, seen_at.seen(seen))
        });
    let spot = Spot {
        pane,
        timeline: timeline(main, thread),
        thread: thread.to_owned(),
        place: Some(main.place().to_owned()),
    };
    let (laid, seen) = (spot.clone(), spot.clone());
    col()
        .key(spot.timeline.clone())
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            if let Some(main) = app.main_with_mut(pane) {
                main.lines.stands(tx, &laid, rect);
            }
            tx.live_only();
        })
        .on_at_bottom_if(move |app: &mut App, end| {
            navigate_view::side_at_end(app, pane, &of_end, end)
        })
        .on_wheel(navigate_view::hears_wheel(pane, spot.timeline.clone()))
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            let by_hand = matches!(at.source, ScrollSource::Direct | ScrollSource::Momentum);
            let now = app.time();
            if let Some(main) = app.main_with_mut(pane) {
                if main
                    .lines
                    .heads(tx, pane, &seen.timeline, &at, by_hand, now)
                {
                    let away = |main: &mut Main| main.side_sees(&seen.thread, None, Some(true));
                    main.in_pane(pane, away);
                }
                main.lines.moved(tx, &seen, &at, !near_end(&at));
            }
            tx.live_only();
        })
        .child(rows)
        .children(line_stays::mark(spot))
}

fn side_row(app: &App, main: &Main, of_row: &str, index: usize, revision: u64, dark: bool) -> El {
    let Some(chat) = main.side_chat(of_row) else {
        return el();
    };
    let Some(line) = chat.rows.get(index) else {
        return el();
    };
    let tight = chat.rows.get(index + 1).is_some_and(|next| match next {
        Row::Item(item) => rows::is_step(item),
        Row::Group { .. } | Row::Live { .. } | Row::Thinking { .. } => true,
        _ => false,
    });
    let mut aside = main.side_aside(of_row, line);
    if let Row::Item(item) | Row::Member(item) = line
        && matches!(item.kind, Kind::Tool(_))
    {
        let source = chat.source(&item.id).unwrap_or(of_row);
        aside.call = Some(source.to_owned());
    }
    let around = match line {
        Row::Item(item) => match &item.kind {
            Kind::Handoff(asked) => handoff_request::around(app, main, &item.id, asked),
            _ => Default::default(),
        },
        _ => Default::default(),
    };
    let shown = Shown {
        look: app.look(dark),
        open: main.open.contains(line.key()),
        // A line that works counts no further than the connection went.
        now: main.counted_at(app.now),
        aside: &aside,
        root: main.view.shell.thread(of_row).map(|row| &*row.root),
        tight,
        pill: false,
        pictures: main.sent_pictures(),
        code: &main.code_blocks,
        html: &main.html,
        apps: &main.mcp_frame,
        dark,
        place: crate::app::html::Place::Side,
        pane: main.pane(),
        secrets: &main.secrets,
        handoffs: &main.handoff_cards,
        around: &around,
        link_cards: &main.link_cards,
        machines: &app.machines.known,
        links: main,
        beside: Some(of_row),
        error: Default::default(),
    };
    let now = matches!(line, Row::Working { paused: None, .. }).then_some(app.now / 1_000);
    let drawn = (
        main.code_blocks.version(),
        (
            main.viewer_version(Some(of_row)),
            media::may_play(line).then(|| main.players_version()),
        ),
        main.html.version,
        // The pane's revision moves when something of a card does.
        main.revision,
        main.pane(),
        around.clone(),
        main.sent_players_drawn(),
        main.tall.get(line.key()).copied(),
        main.links.stamp(line.key()),
        main.find_marks(Some(of_row), line.key()),
    );
    let deps = (
        // The buttons of an approval's card are greyed without a connection.
        (revision, main.no_answer_now().is_some()),
        dark,
        now,
        drawn,
        talia_native_client::time::hour12(),
        broadcast_view::on(app),
        app.look(dark).stamp,
    );
    // It is built when it is scrolled to, so the walk over the pane misses it.
    memo(line.key(), deps, || {
        let row = pane_view::own(main.pane(), rows::view(line, &shown));
        broadcast_view::shown(app, row)
    })
}

/// What is pasted into the field of a side chat. False when the field is to paste it itself.
pub(crate) fn pasted_in(app: &mut App, content: &ClipboardContent, thread: &str) -> bool {
    app.release_undo_keys();
    let formatted = crate::writing_view::words_of(content);
    let content = formatted.as_ref().unwrap_or(content);
    let Some(main) = app.main_mut() else {
        return false;
    };
    // A question's answer has files of its own, beside those of the message.
    let files = main.side_files(thread);
    if crate::writing_view::files_of(main, content, &files)
        || crate::writing_view::picture_of(main, content, &files)
    {
        return true;
    }
    let linked = crate::app::quotes::foreign(content.text()).or_else(|| {
        { main.side_field(thread) }
            .and_then(|field| crate::writing_view::with_links(content, field))
    });
    // The field would find no words on the clipboard.
    let linked = linked.or_else(|| Some(formatted.as_ref()?.text().to_owned()));
    let written = match linked {
        Some(text) => {
            main.paste_side_linked(thread, &text);
            true
        }
        None => main.paste_side_keys(thread, content.text()),
    };
    if written {
        composer::follow_lists(app, Some(thread));
    }
    written
}

fn field(look: &Look, main: &Main, chat: &Chat, thread: &str, carried: bool) -> El {
    let pane = main.pane();
    let (edited, sent) = (thread.to_owned(), thread.to_owned());
    let (typed, changed) = (thread.to_owned(), thread.to_owned());
    let (pasted, secret) = (thread.to_owned(), thread.to_owned());
    // A question's answer has files of its own, beside those of the message.
    let files = main.side_files(thread);
    let (pictured, dropped) = (files.clone(), files.clone());
    let mentioned = thread.to_owned();
    let given = thread.to_owned();
    // A question's answer is written here, and sent or gone on with from here.
    let (placeholder, previous, goes_on) = match ask::answer(look, main, thread, true) {
        Some(answer) => (answer.placeholder, answer.previous, Some(answer.goes_on)),
        None => ("Ask anything...", None, None),
    };
    let label = match (goes_on.is_some(), main.side_is_agent(thread)) {
        (true, _) => crate::ask::OWN,
        (_, true) => "Subagent message",
        (_, false) => "Side chat message",
    };
    let signs = Rc::new(main.attached_signs(look, thread, &chat.field));
    let (pictures, opened) = (Rc::clone(&signs), thread.to_owned());
    let field = main.side_field_drawn(thread, &chat.field);
    let input = TextArea::new(&field)
        .label(label)
        .placeholder(placeholder)
        .plain()
        .width(None)
        .auto_grow(1, 8)
        // A quoted answer is a chip in the field, as in the thread's.
        .pill_icon(crate::composer::pill_sign)
        .pill_image(move |link| pictures.picture(link))
        .pill_style(move |link| signs.style(link))
        .pill_colors(look.link.alpha(0.0), Some(look.link))
        .pill_copy_text(crate::app::quotes::copy_of)
        .on_pill_press(move |app: &mut App, link, _: PointerPress, _: &mut Tx| {
            app.main_mut()
                .is_some_and(|main| main.open_mention(link) || main.open_attached(&opened, link))
        })
        .on_edit(move |app: &mut App| {
            // Of two panes with this chat, the one that the keyboard left does not take it back.
            app.field_of(pane, |main| {
                let elsewhere = main.side_goes_on_elsewhere(pane, &edited);
                main.side_field(&edited).filter(|_| !elsewhere)
            })
        })
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            app.main_mut()
                .is_some_and(|main| main.suggestion_key(Some(&pasted), event, tx))
                || composer::side_enter(app, &pasted, event, tx)
                || composer::paste(app, event, &pictured)
                || crate::writing_view::side_key(app, &pasted, event, tx)
        })
        .on_input_selection(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.side_typed(&typed);
                main.secrets.moved_on();
            }
            composer::follow_lists(app, Some(&typed));
        })
        // Delete takes out the chip behind the caret, which stays where it is.
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.follow_chips(&changed);
            }
        })
        // A key is kept out of this field too.
        .on_input_paste(
            move |app: &mut App, content: &ClipboardContent, _: &mut Tx| {
                pasted_in(app, content, &secret)
            },
        )
        .on_submit(move |app: &mut App, tx: &mut Tx| {
            let (clock, wait) = (tx.clock(), tx.double_click_interval());
            // As in the thread's field: a held key and the second of two presses send nothing.
            if let Some(main) = app.main_mut()
                && !tx.key_repeat()
                && main.return_settled(Some(&sent), clock, wait)
            {
                main.send_side(&sent);
            }
        })
        .build(&look.field)
        .prose()
        .key(format!("{SIDE_FIELD}{thread}"));
    // While a question waits, what stops the turn stands beside what answers.
    let button = match goes_on {
        Some(_) if !main.side_running(thread) => None,
        Some(_) => Some(stop(look, main, thread)),
        None => Some(action(look, main, chat, thread)),
    };
    let line = row().key(composer_key(main));
    let line = if field.focused {
        line.on_escape(composer::escape).escape_band(composer::LAST)
    } else {
        line
    };
    let written = thread.to_owned();
    let line = line.on_focus_within_change(move |app: &mut App, within: bool, _: &mut Tx| {
        let find = app
            .main_mut()
            .and_then(|main| main.find_mut(Some(&written)));
        if let Some(find) = find.filter(|_| within) {
            find.in_bar = false;
        }
    });
    let corners = mentions::corners(main.suggestions_in(Some(thread)).is_some());
    line.mx(INSET)
        .mt(6.0)
        .pl(6.0)
        .pr(8.0)
        .py(8.0)
        .gap(8.0)
        .items_end()
        .corners(corners)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
        .on_drop_files(move |app: &mut App, paths, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.attach_files_to(&dropped, paths);
            }
        })
        .on_payload_drop_as(move |app: &mut App, dragged: &PullDrag, _, _: &mut Tx| {
            crate::pane_view::act_in(app, pane, |app| {
                app.dragging.path = false;
                if let Some(main) = app.main_mut() {
                    main.drop_pull(dragged, Some(&given));
                }
            });
        })
        .on_payload_drop_as(move |app: &mut App, dragged: &TreeDrag, _, _: &mut Tx| {
            crate::pane_view::act_in(app, pane, |app| {
                app.dragging.path = false;
                if let Some(main) = app.main_mut() {
                    main.drop_path(dragged, Some(&mentioned));
                }
            });
        })
        .flex_wrap()
        .justify_end()
        // The lists of `@` and `/` stand over it.
        .child(
            el().key(pane_view::way_back(main, WRITTEN))
                .absolute(0.0, 0.0)
                .w_full()
                .h_full(),
        )
        // Its place is there without it too: the field beside it would be made anew, and lose the
        // keyboard.
        .child(
            match previous {
                Some(previous) => row().child(previous),
                None => el().absolute(0.0, 0.0).size(0.0, 0.0),
            }
            .key("side-before"),
        )
        .child(
            col()
                .key("side-writes")
                .grow(1.0)
                .flex_basis(composer::FIELD_LEAST)
                .min_w(0.0)
                .on_focus_within_change(composer::notes_field)
                .child(input),
        )
        .child(
            row()
                .key("side-sends")
                .gap(8.0)
                .items_end()
                .child(attach(look, &files))
                .children(button)
                .children(goes_on),
        )
        // Last: the field keeps its place in the tree while a row is carried.
        .children(carried.then(|| composer::takes_path(look, corners)))
}

/// `into`: where the files go.
fn attach(look: &Look, into: &str) -> El {
    let into = into.to_owned();
    composer::attach_button(look, "side-attach", false).on_press(
        move |app: &mut App, tx: &mut Tx| {
            composer::pick_files_for(app, tx, into.clone());
        },
    )
}

/// The key, by the pane, of what is as large as the box round a side chat's field.
const WRITTEN: &str = "side-written";

/// The same of what the lists over that field stay inside.
const ROOM: &str = "side-room";

/// The key of what holds a side chat's field. The server is in it: a copy of a server has the same
/// ids, and both can be on the window.
#[must_use]
pub fn composer_key(main: &Main) -> String {
    format!("side-composer:{}", main.quotes.environment)
}

/// Send, or stop while something runs and nothing is written.
fn action(look: &Look, main: &Main, chat: &Chat, thread: &str) -> El {
    let side = Some(thread);
    let editing = main.editing_queued_of(side).is_some();
    let files = main.side_files(thread);
    let attached = !main.pictures_for(&files).is_empty() || !main.files_for(&files).is_empty();
    // A queued message that is edited keeps some words.
    let written = !chat.field.text.trim().is_empty() || attached && !editing;
    let running = main.side_running(thread);
    let stops = !written && !editing && running;
    let open =
        !main.side_deleting(thread) && main.files_ready_of(&files) && !main.edit_is_adding(side);
    // Into the turn that runs, or behind it; with ⌘ (Ctrl) held the other, as in the thread.
    let follows = !stops && !editing && (running || written && main.turn_is_ahead_of(side));
    let queues = main.follow_up_queues_of(side, main.command_held);
    let blocked = main.keys_block_at(&Place::side(thread));
    let connected = matches!(main.view.connection, Connection::Connected { .. });
    let can = connected && (stops || open && written && blocked.is_none());
    let (key, name, sign) = if stops {
        ("side-stop", stop_words(main, thread), &icons::STOP)
    } else if editing {
        ("side-send", "Update queued message", &icons::CHECK)
    } else {
        let words = match main.side_is_agent(thread) {
            true => "Send to subagent",
            false => "Send to side chat",
        };
        let sign = match follows && !queues {
            true => &icons::STEER,
            false => &icons::SEND,
        };
        ("side-send", words, sign)
    };
    // As the thread's own: it keeps its look until Stop takes its place.
    let starts = !written && connected && main.is_starting_turn(thread);
    let (fill, ink) = if can || starts {
        (look.text, look.raised)
    } else {
        (look.code, look.muted)
    };
    let button = round(key, name, sign, (fill, ink)).aria_disabled(!can);
    let button = match blocked.filter(|_| !stops) {
        Some(why) => button.help(why),
        None if stops && !connected => button.help(composer::RECONNECTING),
        None if follows => button.help(composer::follows_help(main, side)),
        None => button,
    };
    if !can {
        return button;
    }
    let thread = thread.to_owned();
    button.on_press(crate::keys::meant(move |app, tx| {
        let other = tx.mods().cmd;
        if let Some(main) = app.main_mut() {
            if stops {
                main.stop_side(&thread);
            } else {
                let queue = main.follow_up_queues_of(Some(&thread), other);
                main.send_side_as(&thread, queue);
            }
        }
    }))
}

fn stop_words(main: &Main, thread: &str) -> &'static str {
    match main.side_is_agent(thread) {
        true => "Stop generation",
        false => "Stop side chat",
    }
}

/// Stops the turn that waits for an answer. It is quieter than what sends that.
fn stop(look: &Look, main: &Main, thread: &str) -> El {
    let connected = matches!(main.view.connection, Connection::Connected { .. });
    let ink = if connected { look.text } else { look.muted };
    let inks = (look.text.alpha(0.08), ink);
    let button = round("side-stop", stop_words(main, thread), &icons::STOP, inks);
    if !connected {
        return button.aria_disabled(true).help(composer::RECONNECTING);
    }
    let thread = thread.to_owned();
    button.on_press(crate::keys::meant(move |app, _| {
        if let Some(main) = app.main_mut() {
            main.stop_side(&thread);
        }
    }))
}

/// A button of the field's own size, with its ground and its ink.
fn round(key: &str, name: &str, sign: &'static Icon, (fill, ink): (Color, Color)) -> El {
    el().key(key.to_owned())
        .role("button")
        // Else the next letter went to the thread beside it (`composer::typed_beside`).
        .preserve_focus_on_press(true)
        .label(name)
        .help(name)
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .fill(fill)
        // One takes the other's place at once, whatever is pressed just then.
        .transition(Transition::none())
        .child(icon(sign, 16.0).color(ink))
}
