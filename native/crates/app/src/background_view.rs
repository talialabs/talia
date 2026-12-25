//! What still runs beside the conversation: a line over the message field with its time, "Details"
//! and "Stop", and under it on request each command, monitor and subagent (the web app's
//! `backgroundWorkNowItems` and `BackgroundWorkDetails`).

use rune::{El, ScrollSpec, col, el, icon, row, text};
use talia_native_client::background::{Kind, Line, Shown, elapsed, elapsed_seconds};
use talia_native_client::time::Millis;

use crate::app::{App, Main};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::{broadcast_view, icons, printed};

/// The lines: first the one that needs the user. `listed`: what the other one tells of has rows of
/// its own beside it, and needs no details.
pub fn lines(look: &Look, main: &Main, now: Millis, listed: bool) -> Vec<El> {
    let (user, own) = main.background_lines();
    // One Stop ends all of it, so it stands on one line only.
    let stop_on_user = own.is_none();
    let user = user.map(|one| line(look, main, now, &one, (stop_on_user, false)));
    let own = own.map(|one| line(look, main, now, &one, (true, listed)));
    user.into_iter().chain(own).collect()
}

fn line(look: &Look, main: &Main, now: Millis, line: &Line, (stops, listed): (bool, bool)) -> El {
    let for_user = line.for_user;
    let (key, sign) = match for_user {
        true => ("user-action-line", &icons::WARNING),
        false if line.all_commands() => ("background-line", &icons::TERMINAL),
        false => ("background-line", &icons::RUNNING),
    };
    let open = main.background_open(for_user) && !listed;
    let words = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .items_center()
        .child(
            text(line.title.as_str())
                .font(TINY_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .children(line.detail.as_deref().map(|detail| {
            text(detail)
                .font(TINY)
                .color(look.muted)
                .min_w(0.0)
                .grow(1.0)
                .truncate()
        }));
    let time = line.started().map(|since| {
        text(elapsed(now - since))
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
    });
    let details = (open || !listed && line.has_details()).then(|| {
        let name = if open { "Hide" } else { "Details" };
        button(look, format!("{key}-details"), name)
            .expanded(open)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_background(for_user);
                }
            })
    });
    let stop = stops.then(|| {
        let stopping = main.background_stopping(now);
        // While a turn runs, Stop ends the turn first; the round button has that.
        let off = stopping || main.is_running();
        let words = if stopping { "Stopping..." } else { "Stop" };
        let button = button(look, format!("{key}-stop"), words);
        if off {
            button.aria_disabled(true).opacity(0.5)
        } else {
            button.on_press(crate::keys::meant(|app, _| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.stop_background(now);
                }
            }))
        }
    });
    let head = row()
        .h(32.0)
        .pl(13.0)
        .pr(8.0)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 14.0).color(look.muted))
        .child(words)
        .children(time)
        .children(details)
        .children(stop);
    col()
        .key(key)
        .role("group")
        .label(line.title.as_str())
        .child(head)
        .children(open.then(|| panel(look, main, now, line)))
}

fn button(look: &Look, key: String, words: &str) -> El {
    row()
        .key(key)
        .h(24.0)
        .px(8.0)
        .radius(8.0)
        .items_center()
        .role("button")
        .focusable(true)
        .label(words)
        .hover_fill(look.hover)
        .child(text(words).font(TINY_MEDIUM).color(look.muted))
}

fn panel(look: &Look, main: &Main, now: Millis, line: &Line) -> El {
    let (watches, work): (Vec<&Shown>, Vec<&Shown>) =
        line.tasks.iter().partition(|shown| shown.task.is_watch());
    let (agents, others): (Vec<&Shown>, Vec<&Shown>) = work
        .into_iter()
        .partition(|shown| shown.task.kind() == Kind::Subagent);
    let headed = !agents.is_empty() && !(others.is_empty() && watches.is_empty());
    let heading = headed.then(|| text("Subagents").font(TINY).color(look.muted));
    let agents = agents.into_iter().map(|shown| {
        // One with a thread of its own opens it.
        let open = shown.child.clone().map(|thread| {
            let label = format!("Open {}", shown.label);
            (thread, label)
        });
        let entry = row()
            .key(shown.task.id.clone())
            .h(20.0)
            .gap(8.0)
            .items_center()
            .child(
                text(shown.label.as_str())
                    .font(TINY)
                    .color(look.muted)
                    .min_w(0.0)
                    .grow(1.0)
                    .truncate(),
            )
            .child(
                text(if shown.waiting { "Waiting" } else { "Running" })
                    .font(TINY)
                    .color(look.faint),
            );
        let entry = match open {
            Some((thread, label)) => entry
                .role("button")
                .focusable(true)
                .label(label.as_str())
                .hover_fill(look.hover)
                .on_secondary_press(crate::small_menu_view::side(&thread))
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.open_subagent(&thread);
                    }
                }),
            None => entry,
        };
        (shown.task.id.clone(), entry)
    });
    let others = others
        .into_iter()
        .map(|shown| (shown.task.id.clone(), task(look, main, now, shown)));
    let watches = watches.into_iter().map(|shown| {
        let words = text(shown.label.as_str())
            .font(TINY)
            .color(look.muted)
            .wrap();
        (shown.task.id.clone(), words)
    });
    let entries: Vec<(String, El)> = agents.chain(others).chain(watches).collect();
    let count = entries.len();
    let entries = (entries.into_iter().enumerate())
        .map(|(at, (id, entry))| branch(look, &id, entry, at + 1 == count));
    col()
        .key(if line.for_user {
            "user-action-work"
        } else {
            "background-work"
        })
        .role("region")
        .label("Background work")
        .max_h(384.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .pl(13.0)
        .pr(8.0)
        .pb(6.0)
        .children(heading)
        .children(entries)
}

/// One entry under its line, set in on the stroke that joins it to the sign above. The stroke goes
/// on past every entry but the last.
fn branch(look: &Look, id: &str, child: El, last: bool) -> El {
    let stroke = look.muted.alpha(0.45);
    let on = (!last).then(|| el().w(1.0).grow(1.0).fill(stroke));
    row()
        .key(format!("entry:{id}"))
        .gap(8.0)
        .child(
            col()
                .w(10.0)
                .child(
                    el().w(10.0)
                        .h(12.0)
                        .border_sides([0.0, 0.0, 1.0, 1.0], stroke),
                )
                .children(on),
        )
        .child(col().grow(1.0).min_w(0.0).pb(4.0).child(child))
}

/// A task's command in the shell's colours. Reading it for them is kept from draw to draw.
fn code(look: &Look, task: &str, command: &str) -> El {
    // The colours are the theme's.
    let version = (command, look.stamp, look.kit.dark);
    broadcast_view::kept(format!("background-command:{task}"), version, || {
        printed::shell_words(look, &printed::code(command))
    })
}

/// A command or a monitor: what it is for, the command, and what it has printed.
fn task(look: &Look, main: &Main, now: Millis, shown: &Shown) -> El {
    let status = || {
        row()
            .gap(8.0)
            .children(
                shown
                    .status
                    .map(|status| text(status).font(TINY).color(look.muted)),
            )
            .children(shown.counting.map(|since| {
                text(elapsed_seconds(now - since))
                    .font(TINY)
                    .color(look.muted)
                    .font_features([(*b"tnum", 1)])
            }))
    };
    let heading = shown.heading();
    let title = heading.as_deref().map(|heading| {
        row()
            .gap(8.0)
            .items_start()
            .child(
                text(heading)
                    .font(TINY)
                    .color(look.muted)
                    .wrap_anywhere()
                    .min_w(0.0)
                    .grow(1.0),
            )
            .child(status())
    });
    let output = shown.output.as_deref().and_then(|item| {
        let detail = main.own_detail(item);
        printed::printed(look, detail.map(|detail| &**detail)).map(|printed| {
            col()
                .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                .px(10.0)
                .py(8.0)
                .child(printed)
        })
    });
    let command = shown.command.as_deref().map(|command| {
        col()
            .radius(8.0)
            .fill(look.code)
            .child(
                row()
                    .px(10.0)
                    .py(5.0)
                    .gap(8.0)
                    .items_start()
                    .child(text("$").font(printed::CODE).color(look.muted))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(code(look, &shown.task.id, command)),
                    )
                    .children(heading.is_none().then(status)),
            )
            .children(output)
    });
    col()
        .key(shown.task.id.clone())
        .gap(3.0)
        .children(title)
        .children(command)
}
