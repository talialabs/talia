//! The list of threads: one card each, newest first, settled ones after a heading.

use rune::{Color, Cycle, El, GrowthSpec, ScrollSpec, Tx, col, el, icon, memo, row, text};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::time::age;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{BADGE, Look, SMALL, SMALL_MEDIUM, TINY, TITLE};

pub const WIDTH: f32 = 256.0;
const CARD: f32 = 76.0;
const GAP: f32 = 4.0;

/// Ten steps a second are enough for a dot, and leave the machine alone.
const PULSE: Cycle = Cycle {
    period: 2.0,
    phase: 0.0,
    stops: &[(0.0, 1.0), (0.5, 0.4), (1.0, 1.0)],
    still: 1.0,
    fps: 10.0,
};

pub fn view(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let count = main.view.shell.threads.len();
    let list = col()
        .key("threads")
        .role("list")
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            CARD + GAP,
            |app: &App, index| {
                let row = app
                    .main()
                    .and_then(|main| main.view.shell.threads.get(index));
                row.map_or("", |row| row.id.as_str()).into()
            },
            move |app: &App, index| {
                let look = app.look(dark);
                let Some(main) = app.main() else { return el() };
                let threads = &main.view.shell.threads;
                let Some(thread) = threads.get(index) else {
                    return el();
                };
                let settles = thread.settled && (index == 0 || !threads[index - 1].settled);
                let chosen = main.thread_id() == Some(&thread.id);
                let age = age(thread.at, app.now);
                let version = (
                    (&thread.title, &thread.project, &thread.provider, &age),
                    (thread.state as u8, settles, chosen, dark),
                );
                memo(&thread.id, version, || {
                    card(look, thread, &age, chosen, settles)
                })
            },
        );
    let list = match count {
        0 if main.view.shell.loaded => col().pt(24.0).px(12.0).child(
            text("No threads yet. Start one in the web app; this one cannot do that so far.")
                .font(SMALL)
                .color(look.muted)
                .wrap(),
        ),
        _ => list,
    };
    col()
        .key("sidebar")
        .w(WIDTH)
        .h_full()
        .role("navigation")
        .label("Threads")
        .child(row().h(52.0).pl(80.0).items_center().window_drag().child(
            // The space on the left is that of the window's own buttons on macOS.
            text("talia").font(TITLE).color(look.text),
        ))
        .child(
            col()
                .key("thread-list")
                .grow(1.0)
                .min_h(0.0)
                .px(8.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
        .child(connection(look, &main.view.connection))
}

fn card(look: &Look, thread: &ThreadRow, age: &str, chosen: bool, settles: bool) -> El {
    let id = thread.id.clone();
    let (fill, hover) = if chosen {
        (look.raised, look.raised)
    } else {
        (look.raised.alpha(0.0), look.hover)
    };
    let mut card = col()
        .key("card")
        .role("listitem")
        .label(format!("{}, {}", thread.title, spoken(thread.state)))
        .focus_selected(chosen)
        .h(CARD)
        .px(10.0)
        .py(9.0)
        .justify_between()
        .radius(8.0)
        .fill(fill)
        .hover_fill(hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_thread(&id);
            }
        })
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(badge(look, &thread.project))
                .child(
                    text(thread.project.as_str())
                        .font(TINY)
                        .color(look.muted)
                        .grow(1.0)
                        .truncate(),
                )
                .child(text(age).font(TINY).color(look.muted)),
        )
        .child(
            text(thread.title.as_str())
                .font(TITLE)
                .color(look.text)
                .truncate(),
        )
        .child(status(look, thread));
    if chosen {
        card = card.box_shadow(look.raised_shadow);
    }
    let card = if thread.settled && !chosen {
        card.opacity(0.7)
    } else {
        card
    };
    let heading = settles.then(|| {
        text("Settled")
            .font(TINY)
            .color(look.muted)
            .px(10.0)
            .pt(12.0)
            .pb(4.0)
    });
    col().pb(GAP).children(heading).child(card)
}

/// Two letters on a colour that belongs to the project.
pub fn badge(look: &Look, project: &str) -> El {
    let mut words = project
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let first = words.next().unwrap_or("?");
    let letters: String = match words.next() {
        Some(second) => first
            .chars()
            .take(1)
            .chain(second.chars().take(1))
            .collect(),
        None => first.chars().take(2).collect(),
    };
    let (fill, ink) = look.badge(project);
    el().size(16.0, 16.0)
        .radius(4.0)
        .center()
        .fill(fill)
        .child(text(letters.to_uppercase()).font(BADGE).color(ink))
}

fn status(look: &Look, thread: &ThreadRow) -> El {
    let (color, words) = match thread.state {
        ThreadState::NeedsApproval => (look.waiting, "Pending approval"),
        ThreadState::NeedsInput => (look.waiting, "Awaiting input"),
        ThreadState::Working => (look.working, "Working"),
        ThreadState::Starting => (look.working, "Connecting"),
        ThreadState::Failed => (look.failed, "Failed"),
        ThreadState::Completed => (look.done, "Completed"),
        ThreadState::Idle => (look.muted, ""),
    };
    let model = text(thread.model.as_str())
        .font(TINY)
        .color(look.muted)
        .grow(1.0)
        .truncate();
    let line = row().gap(6.0).h(16.0).items_center();
    if words.is_empty() {
        return line.child(model);
    }
    line.child(dot(color, thread.state.is_running()))
        .child(text(words).font(TINY).color(color))
        .child(model)
}

fn dot(color: Color, pulses: bool) -> El {
    let dot = el().size(6.0, 6.0).radius(3.0).fill(color);
    if pulses { dot.cycle(PULSE) } else { dot }
}

fn spoken(state: ThreadState) -> &'static str {
    match state {
        ThreadState::NeedsApproval => "pending approval",
        ThreadState::NeedsInput => "awaiting input",
        ThreadState::Working => "working",
        ThreadState::Starting => "connecting",
        ThreadState::Failed => "failed",
        ThreadState::Completed => "completed",
        ThreadState::Idle => "idle",
    }
}

/// Says something only when the connection is not as it should be.
fn connection(look: &Look, state: &Connection) -> El {
    let line = |words: &str, reason: &str, button: Option<El>| {
        col()
            .key("connection")
            .role("status")
            .mx(8.0)
            .mb(8.0)
            .padding(10.0)
            .gap(6.0)
            .radius(8.0)
            .fill(look.raised)
            .child(
                row()
                    .gap(6.0)
                    .items_center()
                    .child(icon(&icons::CLOUD, 16.0).color(look.muted))
                    .child(text(words).font(SMALL_MEDIUM).color(look.text)),
            )
            .children(
                (!reason.is_empty())
                    .then(|| text(reason).font(TINY).color(look.muted).wrap_anywhere()),
            )
            .children(button)
    };
    match state {
        Connection::Connected { .. } => el(),
        Connection::Connecting { failures: 0 } => line("Connecting…", "", None),
        Connection::Connecting { .. } => line("Reconnecting…", "", None),
        Connection::Waiting { reason, .. } => line(
            "Not connected",
            reason,
            Some(button(look, "retry", "Try now", |app, _| {
                if let Some(main) = app.main_mut() {
                    main.act(talia_native_client::Action::RetryNow);
                }
            })),
        ),
        Connection::Blocked { reason, pair_again } => line(
            "Not connected",
            reason,
            Some(if *pair_again {
                button(look, "pair-again", "Pair again", |app, _| app.pair_again())
            } else {
                button(look, "retry", "Try now", |app, _| {
                    if let Some(main) = app.main_mut() {
                        main.act(talia_native_client::Action::RetryNow);
                    }
                })
            }),
        ),
    }
}

/// A plain button of this app.
pub fn button(look: &Look, key: &str, words: &str, press: fn(&mut App, &mut Tx)) -> El {
    el().key(key)
        .self_start()
        .h(28.0)
        .px(10.0)
        .center()
        .radius(7.0)
        .border(1.0, look.line)
        .fill(look.panel)
        .hover(look.hover)
        .on_press(press)
        .child(text(words).font(SMALL_MEDIUM).color(look.text))
}
