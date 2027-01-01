//! What still runs beside the conversation: a line over the message field with its time, "Details"
//! and "Stop", and in a window on request each command, monitor and subagent (the web app's
//! `backgroundWorkNowItems` and `BackgroundWorkDetails`).

use rune::{El, ScrollSpec, col, icon, row, text};
use rune_kit::ButtonVariant;
use talia_native_client::background::{Kind, Line, Shown, elapsed, elapsed_seconds};
use talia_native_client::time::Millis;
use talia_native_parts::values;

use crate::app::{App, Main};
use crate::late::Late;
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::sign_in_view::{button as dialog_button, over_window, strong};
use crate::{broadcast_view, icons, printed};

/// How the work stands that the closed pill does not count among what runs beside it.
const FOR_USER: &str = "Waiting for you";

/// The line of what runs and needs nobody. What needs the user is [`crate::action_view`]'s.
pub fn line(look: &Look, main: &Main, now: Millis, line: &Line) -> El {
    let key = "background-line";
    let sign = match line.all_commands() {
        true => &icons::TERMINAL,
        false => &icons::RUNNING,
    };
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
    let details = line.has_details().then(|| {
        button(look, format!("{key}-details"), "Details").on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_background_work();
            }
        })
    });
    row()
        .key(key)
        .role("group")
        .label(line.title.as_str())
        .h(32.0)
        .pl(13.0)
        .pr(8.0)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 14.0).color(look.muted))
        .child(words)
        .children(time)
        .children(details)
        .child(stop(look, main, now, key))
}

/// Ends all that runs beside the thread, also what waits for the user.
pub(crate) fn stop(look: &Look, main: &Main, now: Millis, key: &str) -> El {
    let stopping = main.background_stopping(now);
    // While a turn runs, Stop ends the turn first; the round button has that.
    let off = stopping || main.is_running();
    let words = if stopping { "Stopping..." } else { "Stop" };
    let button = button(look, format!("{key}-stop"), words);
    if off {
        return button.aria_disabled(true).opacity(0.5);
    }
    button.on_press(crate::keys::meant(|app, _| {
        let now = app.time();
        if let Some(main) = app.main_mut() {
            main.stop_background(now);
        }
    }))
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

/// The window "Background work": each command, monitor and subagent of the line whose "Details" was
/// pressed.
pub fn dialog(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> Option<El> {
    let line = main.background_details()?;
    let look = app.look(dark);
    let close = dialog_button(
        look,
        "background-work-close",
        "Close",
        ButtonVariant::Neutral,
        false,
        Main::close_background_work,
    );
    // What the window's edges, its title and its button leave.
    let high = (window.1 - 180.0).max(96.0);
    let content = col()
        .gap(12.0)
        .child(strong(look, "Background work"))
        .child(
            col()
                .key("background-work")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .gap(8.0)
                .children(entries(look, main, app.now, &line))
                .max_h(high),
        )
        .child(row().justify_end().child(close.autofocus()));
    Some(over_window(
        look,
        "Background work",
        640.0_f32.min(window.0 - 32.0),
        Main::close_background_work,
        content,
    ))
}

/// Each command, monitor and subagent of a line.
pub(crate) fn entries(look: &Look, main: &Main, now: Millis, line: &Line) -> Vec<El> {
    let (watches, work): (Vec<&Shown>, Vec<&Shown>) =
        line.tasks.iter().partition(|shown| shown.task.is_watch());
    let (agents, others): (Vec<&Shown>, Vec<&Shown>) = work
        .into_iter()
        .partition(|shown| shown.task.kind() == Kind::Subagent);
    let headed = !agents.is_empty() && !(others.is_empty() && watches.is_empty());
    let heading = headed.then(|| text("Subagents").font(TINY).color(look.muted));
    let asks =
        |shown: &Shown| { shown.child.as_deref() }.and_then(|child| main.subagent_asks(child));
    // Those that wait for an answer are the first.
    let (asking, quiet): (Vec<&Shown>, Vec<&Shown>) =
        agents.into_iter().partition(|shown| asks(shown).is_some());
    let agents = asking.into_iter().chain(quiet).map(|shown| {
        let asks = asks(shown);
        // One with a thread of its own opens it.
        let open = shown.child.clone().map(|thread| {
            let label = match asks {
                Some(asks) => format!("{asks}: {}", shown.label),
                None => format!("Open {}", shown.label),
            };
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
                text(match asks {
                    Some(asks) => asks,
                    None if shown.task.needs_user => FOR_USER,
                    None if shown.waiting => "Waiting",
                    None => "Running",
                })
                .font(TINY)
                .color(if asks.is_some() {
                    look.working
                } else {
                    look.faint
                }),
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
    let entries = agents.chain(others).chain(watches);
    let entries = entries.map(|(id, entry)| col().key(format!("entry:{id}")).child(entry));
    heading.into_iter().chain(entries).collect()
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
        let said = match shown.task.needs_user {
            true => Some(FOR_USER),
            false => shown.status,
        };
        row()
            .gap(8.0)
            .children(said.map(|status| text(status).font(TINY).color(look.muted)))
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
        let late = Late {
            item,
            beside: None,
            away: main.is_away(),
        };
        printed::printed(look, detail.map(|detail| &**detail), Some(late)).map(|printed| {
            col()
                .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                .px(10.0)
                .py(8.0)
                .child(printed)
        })
    });
    let command = shown.command.as_deref().map(|command| {
        col()
            .radius(values::CONTROL)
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
