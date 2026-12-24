//! The messages that wait for their turn, over the message field, as the web app's
//! `QueuedRunsControl`.

use rune::{Cursor, Drag, El, Icon, Phase, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::quotes;
use talia_native_client::thread::Queued;
use talia_native_client::turns::queue::{self, VISIBLE_ROWS};

use crate::app::{App, Main};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::{icons, palette_view};

/// From one row to the next.
const ROW: f32 = 26.0 + GAP;
const GAP: f32 = 2.0;

pub fn view(look: &Look, main: &Main) -> Option<El> {
    let listed = main.thread().map_or(&[][..], |thread| &thread.queued);
    let open = main.thread_id()?;
    let sending: Vec<(&str, &str, usize)> = main.sent_queued(open).collect();
    let count = listed.len() + sending.len();
    if count == 0 {
        return None;
    }
    let long = count > VISIBLE_ROWS;
    let all = main.turns.queue_all;
    let shown = if long && !all {
        VISIBLE_ROWS - 1
    } else {
        count
    };
    // While one is dragged they stand as they would after the drop.
    let mut order: Vec<&Queued> = listed.iter().collect();
    if let Some((run, to)) = main.dragged_queued()
        && let Some(from) = order.iter().position(|one| one.run == run)
    {
        let dragged = order.remove(from);
        order.insert(to.min(order.len()), dragged);
    }
    let runs: Vec<&str> = order.iter().map(|one| one.run.as_str()).collect();
    let rows = order.iter().take(shown).enumerate();
    let rows = rows.map(|(index, one)| queued(look, main, &runs, (index, count), shown, one));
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
        line_of(look, id, label, mark, words, attachments, open)
            .children(full(look, id, words, open))
    });
    let more = long.then(|| {
        let words = if all {
            "Show fewer".to_owned()
        } else {
            format!("Show all {count} queued")
        };
        row().key("queue-more-row").justify_end().child(
            text(words)
                .key("queue-more")
                .role("button")
                .focusable(true)
                .expanded(all)
                .font(TINY_MEDIUM)
                .color(look.muted)
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.turns.queue_all = !main.turns.queue_all;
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
            .px(14.0)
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
fn line_of(
    look: &Look,
    key: &str,
    label: String,
    mark: El,
    words: &str,
    attachments: usize,
    open: bool,
) -> El {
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
    let line = row()
        .key(key.to_owned())
        .role("listitem")
        .label(label)
        .hover_group()
        .gap(8.0)
        .child(mark);
    if open {
        line.min_h(26.0)
            .py(4.0)
            .items_start()
            .child(said.wrap_anywhere())
    } else {
        line.h(26.0).items_center().child(said.truncate())
    }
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
    let button = sign(look, drawn, true)
        .key("show-queued")
        .label(name)
        .help(name)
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
fn grip(look: &Look, run: &str, index: usize, shown: usize) -> El {
    let run = run.to_owned();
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
                    let to = (drag.data + (drag.dy / ROW).round()).clamp(0.0, last);
                    main.drag_queued(&run, to as usize);
                }
                Phase::Up => main.drop_queued(!drag.cancelled()),
            }
        })
}

/// `at`: its place among all that wait, those on their way too.
fn queued(
    look: &Look,
    main: &Main,
    runs: &[&str],
    at: (usize, usize),
    shown: usize,
    one: &Queued,
) -> El {
    let (index, count) = at;
    let editing = main.editing_queued() == Some(one.run.as_str());
    let mark = if runs.len() > 1 && !editing {
        grip(look, &one.run, index, shown)
    } else {
        icon(&icons::QUEUE, 13.0).color(look.muted)
    };
    let label = format!("Queued message {} of {count}, not sent", index + 1);
    let open = main.turns.queue_open.contains(&one.message);
    let line = line_of(
        look,
        &one.run,
        label,
        mark,
        &one.text,
        one.attachments.len(),
        open,
    );
    let full = full(look, &one.message, &one.text, open);
    if editing {
        let cancel = word(look, "cancel-edit", "Cancel").label("Cancel editing queued message");
        let cancel = if main.is_saving_keys() {
            cancel.disabled(true)
        } else {
            cancel.on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.cancel_queued_edit();
                }
            })
        };
        return line
            .children(full)
            .child(text("Editing in the composer").font(TINY).color(look.muted))
            .child(cancel);
    }
    let moves = (runs.len() > 1).then(|| {
        row()
            .key("moves")
            .child(mover(look, one, "move-up", "Move up", runs, index, false))
            .child(mover(
                look,
                one,
                "move-down",
                "Move down",
                runs,
                index,
                true,
            ))
    });
    let run = one.run.clone();
    let send = main.missing_folder().is_none().then(|| {
        send_now(look, main, index == 0).on_press(crate::keys::meant_for(move |main| {
            main.send_queued(&run);
        }))
    });
    let blocked = main.edit_blocked().filter(|_| one.editable);
    let can_edit = one.editable && blocked.is_none();
    let run = one.run.clone();
    let edit = sign(look, &icons::PENCIL, can_edit)
        .key("edit-queued")
        .label("Edit queued message")
        .help(blocked.unwrap_or("Edit in the composer"))
        .help_above();
    let edit = if can_edit {
        edit.on_press(move |app: &mut App, tx: &mut rune::Tx| {
            if let Some(main) = app.main_mut() {
                main.edit_queued(&run);
                crate::composer::focus(main, tx);
            }
        })
    } else {
        edit.disabled(true)
    };
    let run = one.run.clone();
    let remove = sign(look, &icons::CLOSE, true)
        .key("remove-queued")
        .label("Remove queued message")
        .help("Remove from queue")
        .help_above()
        .on_press(crate::keys::meant_for(move |main| {
            main.queued(&run, false);
        }));
    line.children(moves)
        .children(full)
        .children(send)
        .child(edit)
        .child(remove)
}

fn word(look: &Look, key: &str, words: &str) -> El {
    text(words)
        .key(key)
        .role("button")
        .focusable(true)
        .font(TINY_MEDIUM)
        .color(look.muted)
}

/// "Send now", which says what it does and with which keys; the `first` row also shows them, as
/// those keys send that one (`QueuedRunsControl.tsx`).
fn send_now(look: &Look, main: &Main, first: bool) -> El {
    let does = if main.is_running() {
        "Send into the current turn"
    } else {
        "Start a turn with this message"
    };
    let keys = palette_view::keys_of(main, "thread.steerQueuedMessage").filter(|_| first);
    let help = match &keys {
        Some(keys) => format!("{does} ({keys})"),
        None => does.to_owned(),
    };
    let button = match keys {
        Some(keys) => row()
            .key("send-queued")
            .role("button")
            .label("Send now")
            .focusable(true)
            .gap(4.0)
            .child(text("Send now").font(TINY_MEDIUM).color(look.muted))
            .child(text(chip(&keys)).font(TINY).color(look.faint)),
        None => word(look, "send-queued", "Send now"),
    };
    button.help(help).help_above()
}

/// The keys as the button shows them: `Ctrl↵`, `⌃↵`.
fn chip(keys: &str) -> String {
    keys.replace('+', "").replace("Enter", "↵")
}

fn sign(look: &Look, drawn: &'static Icon, on: bool) -> El {
    let ink = if on { look.muted } else { look.faint };
    let button = el()
        .role("button")
        .focusable(on)
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .child(icon(drawn, 13.0).color(ink));
    if on {
        button.hover_fill(look.hover)
    } else {
        button
    }
}

fn mover(
    look: &Look,
    one: &Queued,
    key: &str,
    words: &str,
    runs: &[&str],
    index: usize,
    down: bool,
) -> El {
    let there = queue::moved(runs, index, down).is_some();
    let drawn = if down {
        &icons::ARROW_DOWN
    } else {
        &icons::SEND
    };
    let button = sign(look, drawn, there).key(key).label(words);
    if !there {
        return button.disabled(true);
    }
    let run = one.run.clone();
    button.on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.move_queued(&run, down);
        }
    })
}
