//! Side chats: the card's list of those the open thread has, and one of them in the right panel
//! with its own field (`SideThreadPane`).

use rune::{Color, El, GrowthSpec, ScrollSpec, Shadow, Tx, col, el, icon, memo, row, text};
use rune_kit::TextArea;
use talia_native_client::connection::State as Connection;
use talia_native_client::timeline::Row;

use crate::app::forks::{Chat, SideLine};
use crate::app::{App, Main, Screen};
use crate::look::{COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::rows::{self, Shown};
use crate::{icons, thread};

/// The card's "Side chats", which a thread without them does not have.
pub fn section(look: &Look, main: &Main) -> Option<El> {
    let lines = main.side_chats();
    if lines.is_empty() {
        return None;
    }
    let running = lines.iter().filter(|line| line.running).count();
    let heading = row()
        .key("side-chats-heading")
        .h(28.0)
        .pl(12.0)
        .pr(8.0)
        .items_center()
        .child(
            text("Side chats")
                .font(SMALL_MEDIUM)
                .color(look.muted)
                .grow(1.0),
        )
        .children((running > 0).then(|| {
            text(format!("{running} running"))
                .font(TINY)
                .color(look.muted)
        }));
    let alpha = if look.kit.dark { 0.24 } else { 0.06 };
    let listed = col()
        .key("side-chats-list")
        .padding(2.0)
        .radius(10.0)
        .fill(look.raised)
        .box_shadow(Shadow {
            y: 1.0,
            blur: 2.0,
            color: Color::BLACK.alpha(alpha),
            ..Shadow::default()
        })
        .children(lines.into_iter().map(|line| entry(look, line)));
    Some(
        col()
            .key("side-chats")
            .role("group")
            .label("Side chats")
            .gap(4.0)
            .child(heading)
            .child(listed),
    )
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
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_side_chat(&thread);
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
}

const SIDE: Words = Words {
    group: "Side chat",
    log: "Side chat conversation",
    gone: "This side chat was deleted.",
    loading: None,
};

const AGENT: Words = Words {
    group: "Thread",
    log: "Conversation of the thread",
    gone: "This thread is no longer there.",
    loading: Some("Loading the thread…"),
};

/// The panel's tab of the side chat `thread`.
pub fn pane(app: &App, main: &Main, dark: bool, thread: &str) -> El {
    read(app, main, dark, thread, &SIDE)
}

/// Any thread beside something else, read and written to as a side chat is
/// (`WorkflowThreadPane`). One its provider runs takes no messages.
pub fn beside(app: &App, main: &Main, dark: bool, thread: &str) -> El {
    read(app, main, dark, thread, &AGENT)
}

fn read(app: &App, main: &Main, dark: bool, thread: &str, words: &Words) -> El {
    let look = app.look(dark);
    let frame = col()
        .key(format!("side-pane-{thread}"))
        .role("group")
        .label(words.group)
        .grow(1.0)
        .min_h(0.0);
    let row = main.view.shell.thread(thread);
    if main.view.shell.loaded && row.is_none() {
        return frame.child(hint(look, words.gone));
    }
    let Some(chat) = main.side_chat(thread) else {
        return frame.children(words.loading.map(|loading| hint(look, loading)));
    };
    let read = if let Some(problem) = chat.problem() {
        hint(look, problem)
    } else {
        conversation(main, dark, chat, thread, words.log)
    };
    let takes = row.is_none_or(|row| row.runs_under.is_none());
    frame
        .child(read)
        .children(takes.then(|| field(look, main, chat, thread)))
}

fn hint(look: &Look, words: &str) -> El {
    col()
        .key("hint")
        .grow(1.0)
        .center()
        .px(COLUMN_PAD)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn conversation(main: &Main, dark: bool, chat: &Chat, thread: &str, label: &str) -> El {
    let (of_key, of_row, of_height) = (thread.to_owned(), thread.to_owned(), thread.to_owned());
    let revision = main.side_revision();
    let rows = col()
        .key("rows")
        .role("log")
        .label(label.to_owned())
        .w_full()
        .px(16.0)
        .pb(16.0)
        .selection_group(true)
        .growth(GrowthSpec::default())
        .virtual_rows(
            chat.rows.len(),
            80.0,
            move |app: &App, index| {
                let chat = app.main().and_then(|main| main.side_chat(&of_key));
                let row = chat.and_then(|chat| chat.rows.get(index));
                row.map_or("", Row::key).into()
            },
            move |app: &App, index| {
                let Some(main) = app.main() else { return el() };
                let Some(chat) = main.side_chat(&of_row) else {
                    return el();
                };
                let Some(line) = chat.rows.get(index) else {
                    return el();
                };
                let tight = chat.rows.get(index + 1).is_some_and(|next| match next {
                    Row::Item(item) => rows::is_step(item),
                    Row::Group { .. } | Row::Live { .. } => true,
                    _ => false,
                });
                let aside = main.side_aside(line);
                let shown = Shown {
                    look: app.look(dark),
                    open: main.open.contains(line.key()),
                    now: app.now,
                    aside: &aside,
                    root: main.view.shell.thread(&of_row).map(|row| &*row.root),
                    tight,
                    pictures: main.sent_pictures(),
                    code: &main.code_blocks,
                    machines: &app.machines.known,
                };
                let now =
                    matches!(line, Row::Working { paused: None, .. }).then_some(app.now / 1_000);
                let deps = (revision, dark, now, main.code_blocks.version());
                memo(line.key(), deps, || rows::view(line, &shown))
            },
        )
        .virtual_rows_version(revision)
        .virtual_row_estimates(move |app: &App, index| {
            let chat = app.main()?.side_chat(&of_height)?;
            Some(thread::estimate(chat.rows.get(index)?))
        });
    col()
        .key("side-timeline")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .child(rows)
}

fn field(look: &Look, main: &Main, chat: &Chat, thread: &str) -> El {
    let (edited, sent) = (thread.to_owned(), thread.to_owned());
    let input = TextArea::new(&chat.field)
        .label("Side chat message")
        .placeholder("Message")
        .plain()
        .width(None)
        .auto_grow(1, 8)
        // A quoted answer is a chip in the field, as in the thread's.
        .pill_icon(|_| Some(&icons::QUOTE))
        .pill_colors(look.link.alpha(0.0), Some(look.link))
        .on_edit(move |app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.side_field(&edited) {
                Some(field) => field,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.send_side(&sent);
            }
        })
        .build(&look.kit)
        .key(format!("side-field-{thread}"));
    let button = action(look, main, chat, thread);
    row()
        .key("side-composer")
        .mx(12.0)
        .mb(12.0)
        .mt(6.0)
        .pl(6.0)
        .pr(8.0)
        .py(8.0)
        .gap(8.0)
        .items_end()
        .radius(18.0)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
        .child(col().grow(1.0).min_w(0.0).child(input))
        .child(button)
}

/// Send, or stop while something runs and nothing is written.
fn action(look: &Look, main: &Main, chat: &Chat, thread: &str) -> El {
    let written = !chat.field.text.trim().is_empty();
    let stops = !written && main.side_running(thread);
    let can = stops || written && matches!(main.view.connection, Connection::Connected { .. });
    let (key, name, sign) = if stops {
        ("side-stop", "Stop side chat", &icons::STOP)
    } else {
        ("side-send", "Send to side chat", &icons::SEND)
    };
    let (fill, ink) = if can {
        (look.text, look.raised)
    } else {
        (look.code, look.muted)
    };
    let button = el()
        .key(key)
        .role("button")
        .label(name)
        .aria_disabled(!can)
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .fill(fill)
        .child(icon(sign, 16.0).color(ink));
    if !can {
        return button;
    }
    let thread = thread.to_owned();
    button.on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            if stops {
                main.stop_side(&thread);
            } else {
                main.send_side(&thread);
            }
        }
    })
}
