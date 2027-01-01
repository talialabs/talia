//! The messages that wait for their turn, over the message field, as the web app's
//! `QueuedRunsControl`.

use rune::{Cursor, Drag, El, Icon, Phase, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::quotes;
use talia_native_client::thread::Queued;
use talia_native_client::turns::queue::{self, VISIBLE_ROWS};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use crate::app::{App, Main};
use crate::forks_view::SIDE_FIELD;
use crate::look::{Look, TINY, lane_pad};
use crate::pressed_words;
use crate::{icons, palette_view, pane_view};

/// The line with a message's words, and the one with its buttons where they have one of their own.
const LINE: f32 = 26.0;
const BUTTONS: f32 = 24.0;
const GAP: f32 = 2.0;
/// What the list has on its sides.
const PAD: f32 = 14.0;
/// The first row's buttons need 300 points. In a list less wide than this too little of the message
/// was left, or its last buttons were outside.
const ONE_LINE: f32 = 420.0;

/// Whose queue is drawn.
#[derive(Clone, Copy)]
struct Of<'a> {
    main: &'a Main,
    /// A side chat; none for the open thread.
    side: Option<&'a str>,
    /// The buttons stand under the words, as in the web app. Two lines, and not signs alone: by its
    /// words one knows which message it is, and "Send now" keeps its own.
    narrow: bool,
}

impl Of<'_> {
    /// What a button does with the queue.
    fn act(
        &self,
        act: impl Fn(&mut Main, Option<&str>) + 'static,
    ) -> impl Fn(&mut App, &mut Tx) + 'static {
        let side = self.side.map(str::to_owned);
        move |app, _| {
            if let Some(main) = app.main_mut() {
                act(main, side.as_deref());
            }
        }
    }

    /// The same for one that the second of two quick presses does not press.
    fn meant(
        &self,
        act: impl Fn(&mut Main, Option<&str>) + 'static,
    ) -> impl Fn(&mut App, &mut Tx) + 'static {
        crate::keys::meant(self.act(act))
    }
}

/// The queue of the open thread, over its message field.
pub fn view(look: &Look, main: &Main) -> Option<El> {
    let wide = main.navigate.size.0;
    // What the message field and this list have on their sides.
    list(look, main, None, wide, wide - 2.0 * (lane_pad(wide) + 18.0))
}

/// That of the side chat `side`, over its field, where the list has `room` points of a pane that is
/// `wide`.
pub fn beside(look: &Look, main: &Main, side: &str, wide: f32, room: f32) -> Option<El> {
    list(look, main, Some(side), wide, room - 2.0 * PAD)
}

fn list(look: &Look, main: &Main, side: Option<&str>, wide: f32, room: f32) -> Option<El> {
    // Nought: not laid out yet.
    let narrow = wide > 0.0 && room < ONE_LINE;
    let of = Of { main, side, narrow };
    let listed = main.waiting_queue(side);
    let open = side.or_else(|| main.thread_id())?;
    let sending: Vec<(&str, &str, usize)> = main.sent_queued(open).collect();
    let count = listed.len() + sending.len();
    if count == 0 {
        return None;
    }
    let long = count > VISIBLE_ROWS;
    let all = main.turns.queue_all.contains(open);
    let shown = if long && !all {
        VISIBLE_ROWS - 1
    } else {
        count
    };
    // While one is dragged they stand as they would after the drop.
    let mut order: Vec<&Queued> = listed;
    if let Some((run, to)) = main.dragged_queued()
        && let Some(from) = order.iter().position(|one| one.run == run)
    {
        let dragged = order.remove(from);
        order.insert(to.min(order.len()), dragged);
    }
    let runs: Vec<&str> = order.iter().map(|one| one.run.as_str()).collect();
    let rows = order.iter().take(shown).enumerate();
    let rows = rows.map(|(index, one)| queued(look, of, &runs, (index, count), shown, one));
    // Those on their way stand behind, with nothing to do with them yet.
    let room = shown.saturating_sub(order.len());
    let ours = sending.into_iter().enumerate().take(room);
    let ours = ours.map(|(at, (id, words, attachments))| {
        let label = format!(
            "Queued message {} of {count}, sending",
            order.len() + at + 1
        );
        let mark = icon(&icons::QUEUE, 13.0).color(look.muted);
        let open = main.turns.queue_open.contains(id);
        let line = line_of(look, mark, words, attachments, open);
        row_of(
            id,
            label,
            line,
            full(look, id, words, open).into_iter().collect(),
            false,
        )
    });
    let more = long.then(|| {
        let words = if all {
            "Show fewer".to_owned()
        } else {
            format!("Show all {count} queued")
        };
        let thread = open.to_owned();
        row().key("queue-more-row").justify_end().child(
            pressed_words::act(words)
                .build(look.paint())
                .key("queue-more")
                .expanded(all)
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        let all = &mut main.turns.queue_all;
                        if !all.remove(&thread) {
                            all.insert(thread.clone());
                        }
                    }
                }),
        )
    });
    let plural = if count == 1 { "message" } else { "messages" };
    Some(
        col()
            .key("queue")
            .role("list")
            .label(format!("{count} queued {plural}"))
            .px(PAD)
            .pt(8.0)
            .gap(GAP)
            // A long queue scrolls; the conversation above keeps its room.
            .child(
                col()
                    .key("queue-rows")
                    .max_h(192.0)
                    .scroll(ScrollSpec::default())
                    .children(rows.chain(ours)),
            )
            .children(more),
    )
}

/// A waiting message's mark and words: on one line, or in full where it is `open`.
fn line_of(look: &Look, mark: El, words: &str, attachments: usize, open: bool) -> El {
    let words = quotes::labelled(words);
    let words = words.trim();
    let words = match (words, attachments) {
        ("", 1) => "1 attachment".to_owned(),
        ("", files) => format!("{files} attachments"),
        (words, _) if open => words.to_owned(),
        // As the web app's line: the breaks are spaces, and what does not fit is cut off.
        (words, _) => {
            let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
            words.chars().take(600).collect()
        }
    };
    let said = text(words).font(TINY).color(look.text).grow(1.0).min_w(0.0);
    let line = row().gap(8.0).child(mark);
    if open {
        line.min_h(LINE)
            .py(4.0)
            .items_start()
            .child(said.wrap_anywhere())
    } else {
        line.h(LINE).items_center().child(said.truncate())
    }
}

/// A message with what can be done with it, beside its words or `under` them. Both ways it is the
/// same two boxes, each with its key: a window that is made narrower while a grip is dragged or has
/// the keyboard must not give the grip another place in the tree.
fn row_of(key: &str, label: String, line: El, buttons: Vec<El>, under: bool) -> El {
    let any = !buttons.is_empty();
    let buttons = row()
        .key("queue-buttons")
        .items_center()
        .justify_end()
        .children(buttons);
    let line = line.key("queue-line");
    let one = if under {
        col().child(line).child(buttons.h(BUTTONS))
    } else {
        // They stay at the first line of a message that is shown in full.
        let buttons = buttons.h(LINE).gap(8.0);
        let one = row().items_start().gap(if any { 8.0 } else { 0.0 });
        one.child(line.grow(1.0).min_w(0.0)).child(buttons)
    };
    one.key(key.to_owned())
        .role("listitem")
        .label(label)
        .hover_group()
}

/// The button that shows a message in full, where it has words. It is there while the pointer or
/// the keys are on the row, and stays while the message is open.
fn full(look: &Look, message: &str, words: &str, open: bool) -> Option<El> {
    if words.trim().is_empty() {
        return None;
    }
    let (drawn, name) = match open {
        true => (&icons::CHEVRON_UP, "Show less"),
        false => (&icons::CHEVRON_DOWN, "Show more"),
    };
    let message = message.to_owned();
    let button = sign(drawn, name)
        .help(name)
        .build(look.paint())
        .key("show-queued")
        .help_above()
        .expanded(open)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                let shown = &mut main.turns.queue_open;
                if !shown.remove(&message) {
                    shown.insert(message.clone());
                }
            }
        });
    Some(match open {
        true => button,
        false => button.group_opacity(0.0, 1.0),
    })
}

/// Takes a queued message to another of the `shown` places. Escape puts it back.
fn grip(look: &Look, of: Of<'_>, run: &str, index: usize, shown: usize) -> El {
    let run = run.to_owned();
    let side = of.side.map(str::to_owned);
    // From one row to the next.
    let step = LINE + if of.narrow { BUTTONS } else { 0.0 } + GAP;
    el().key("grip")
        .size(13.0, 26.0)
        .center()
        .role("button")
        .label("Reorder queued message")
        .help("Drag to reorder")
        .cursor(Cursor::Grab)
        .child(icon(&icons::GRIP, 13.0).color(look.muted))
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            match drag.phase {
                // The places are counted in rows of one line.
                Phase::Down => {
                    main.turns.queue_open.clear();
                    drag.data = index as f32;
                }
                Phase::Move => {
                    let last = shown.saturating_sub(1) as f32;
                    let to = (drag.data + (drag.dy / step).round()).clamp(0.0, last);
                    main.drag_queued(&run, to as usize);
                }
                Phase::Up => main.drop_queued(side.as_deref(), !drag.cancelled()),
            }
        })
}

/// `at`: its place among all that wait, those on their way too.
fn queued(
    look: &Look,
    of: Of<'_>,
    runs: &[&str],
    at: (usize, usize),
    shown: usize,
    one: &Queued,
) -> El {
    let (index, count) = at;
    let Of { main, side, narrow } = of;
    let editing = main.editing_queued_of(side) == Some(one.run.as_str());
    let mark = if runs.len() > 1 && !editing {
        grip(look, of, &one.run, index, shown)
    } else {
        icon(&icons::QUEUE, 13.0).color(look.muted)
    };
    let label = format!("Queued message {} of {count}, not sent", index + 1);
    let open = main.turns.queue_open.contains(&one.message);
    let line = line_of(look, mark, &one.text, one.attachments.len(), open);
    let full = full(look, &one.message, &one.text, open);
    if editing {
        let saving = main.saves_keys(side);
        let cancel = Button::new("Cancel")
            .size(Size::Xs)
            .variant(Variant::Ghost)
            .disabled(saving)
            .build(look.paint())
            .key("cancel-edit")
            .label("Cancel editing queued message");
        let cancel = if saving {
            cancel
        } else {
            cancel.on_press(of.act(|main, side| main.cancel_queued_edit_of(side)))
        };
        let says = text("Editing in the composer").font(TINY).color(look.muted);
        let mut buttons: Vec<El> = full.into_iter().collect();
        buttons.extend([says, cancel]);
        return row_of(&one.run, label, line, buttons, narrow);
    }
    let moves = (runs.len() > 1).then(|| {
        row()
            .key("moves")
            .child(mover(look, of, one, runs, index, false))
            .child(mover(look, of, one, runs, index, true))
    });
    let run = one.run.clone();
    let send = (!main.lacks_folder(side)).then(|| {
        let send = send_now(look, of, one, index == 0);
        if main.stop_blocks(side, one) {
            return send;
        }
        send.on_press(of.meant(move |main, side| main.send_queued(side, &run)))
    });
    let blocked = main.edit_blocked(side).filter(|_| one.editable);
    let can_edit = one.editable && blocked.is_none();
    let run = one.run.clone();
    let edit = sign(&icons::PENCIL, "Edit queued message")
        .help(blocked.unwrap_or("Edit in the composer"))
        .disabled(!can_edit)
        .build(look.paint())
        .key("edit-queued")
        .help_above();
    let edit = if can_edit {
        let side = side.map(str::to_owned);
        edit.on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.edit_queued_of(side.as_deref(), &run);
                match &side {
                    Some(side) => pane_view::focus(main, tx, &format!("{SIDE_FIELD}{side}")),
                    None => crate::composer::focus(main, tx),
                }
            }
        })
    } else {
        edit
    };
    let run = one.run.clone();
    let remove = sign(&icons::CLOSE, "Remove queued message")
        .help("Remove from queue")
        .build(look.paint())
        .key("remove-queued")
        .help_above()
        .on_press(of.meant(move |main, side| main.queued(side, &run, false)));
    let buttons = { moves.into_iter() }.chain(full).chain(send);
    let buttons = buttons.chain([edit, remove]).collect();
    row_of(&one.run, label, line, buttons, narrow)
}

/// "Send now", which says what it does and with which keys; the `first` row also shows them, as
/// those keys send that one (`QueuedRunsControl.tsx`), where there is room. Without the web app's
/// arrow, which is that of "Move up" here.
fn send_now(look: &Look, of: Of<'_>, one: &Queued, first: bool) -> El {
    let Of { main, side, narrow } = of;
    let stopping = main.stop_blocks(side, one);
    let (ends, runs) = match side {
        Some(side) => (main.is_stopping(side), main.side_running(side)),
        None => (main.open_is_stopping(), main.is_running()),
    };
    let does = if stopping {
        "Wait until the turn has stopped"
    } else if ends {
        // The turn is a compaction, or this is a command.
        "Send as soon as the turn has stopped"
    } else if runs {
        "Send into the current turn"
    } else {
        "Start a turn with this message"
    };
    let keys = palette_view::keys_of(main, "thread.steerQueuedMessage");
    let help = match keys.as_ref().filter(|_| first) {
        Some(keys) if !stopping => format!("{does} ({keys})"),
        _ => does.to_owned(),
    };
    Button::new("Send now")
        .size(Size::Xs)
        .variant(Variant::GhostMuted)
        .help(help)
        .disabled(stopping)
        .build(look.paint())
        .key("send-queued")
        .children(keys.filter(|_| !narrow).map(|keys| {
            let shown = text(chip(&keys)).font(TINY).color(look.faint);
            // The other rows leave the same room, so that the buttons of all stand in columns.
            match first {
                true => shown,
                false => shown.opacity(0.0).a11y_hidden(),
            }
        }))
        .help_above()
}

/// The keys as the button shows them: `Ctrl↵`, `⌃↵`.
fn chip(keys: &str) -> String {
    keys.replace('+', "").replace("Enter", "↵")
}

/// A button of an icon at the end of a message's line.
fn sign(drawn: &'static Icon, name: &str) -> IconButton {
    IconButton::new(drawn, name)
        .size(Square::Xs)
        .variant(Variant::GhostMuted)
        .icon_size(13.0)
}

fn mover(look: &Look, of: Of<'_>, one: &Queued, runs: &[&str], index: usize, down: bool) -> El {
    let there = queue::moved(runs, index, down).is_some();
    let (key, words, drawn) = match down {
        true => ("move-down", "Move down", &icons::ARROW_DOWN),
        false => ("move-up", "Move up", &icons::SEND),
    };
    let button = sign(drawn, words)
        .disabled(!there)
        .build(look.paint())
        .key(key.to_owned());
    if !there {
        return button;
    }
    let run = one.run.clone();
    button.on_press(of.meant(move |main, side| main.move_queued(side, &run, down)))
}
