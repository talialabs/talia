//! The list of threads as the web app draws it: a search field, a card for each thread that needs
//! the user or rests, and under them the shelves "Working" and "Settled". The web app's folder and
//! new-thread buttons and its row of pages at the bottom are not here: this app has not got those.

use std::sync::Arc;

use rune::{
    Cycle, El, GrowthSpec, Icon, Key, KeyEvent, PointerPress, ScrollSpec, TextEdit, Tx, col, el,
    icon, memo, row, text,
};
use rune_kit::TextInput;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::wake_label;
use talia_native_client::time::{Millis, age, working};

use crate::app::{App, Main, Screen};
use crate::composer;
use crate::environments;
use crate::find_view;
use crate::icons;
use crate::keyboard_view;
use crate::look::{BADGE, BODY, Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::pages_view;

pub const WIDTH: f32 = 256.0;
/// The key of the field that renames a thread.
pub const RENAME: &str = "rename";
/// What is left of a hidden sidebar: room for the window's buttons, and the one that brings it back.
pub const RAIL: f32 = 80.0;
const CARD: f32 = 78.0;
/// A card and the space around it.
const PITCH: f32 = 83.0;
/// A settled thread is one line.
const SLIM: f32 = 36.0;
const SLIM_PITCH: f32 = 40.0;
/// An open shelf shows this much of itself and scrolls.
const SHELF: f32 = 4.0 * PITCH;

/// Ten steps a second are enough for a sign that something runs, and leave the machine alone.
const PULSE: Cycle = Cycle {
    period: 2.0,
    phase: 0.0,
    stops: &[(0.0, 1.0), (0.5, 0.4), (1.0, 1.0)],
    still: 1.0,
    fps: 10.0,
};

type Threads = Arc<[Arc<ThreadRow>]>;

pub fn view(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    if main.sidebar_hidden {
        return rail(main, look);
    }
    let all: Vec<&Arc<ThreadRow>> = { main.view.shell.threads.iter() }
        .filter(|row| row.section != Section::Unlisted && main.in_scope(&row.project_id))
        .collect();
    let these = |keep: &dyn Fn(&ThreadRow) -> bool| -> Threads {
        all.iter()
            .filter(|row| keep(row))
            .map(|row| Arc::clone(row))
            .collect()
    };
    let searching = !main.thread_query().is_empty();
    let listed = these(&|row| row.section == Section::Active);
    // Nothing runs, waits or is listed, and a settled thread says it only under a filter.
    let none = main.view.shell.loaded
        && all.iter().all(|row| row.section == Section::Settled)
        && (all.is_empty() || !main.scoped_projects().is_empty());
    let list = if searching {
        find_view::results(app, main, dark)
    } else if none {
        find_view::no_threads(look, main)
    } else {
        cards("threads", listed, dark)
    };
    let shelves = (!searching).then(|| {
        col().px(8.0).children(
            [
                (Shelf::Working, Section::Working),
                (Shelf::Snoozed, Section::Snoozed),
                (Shelf::Settled, Section::Settled),
            ]
            .into_iter()
            .filter_map(|(which, section)| {
                let threads = these(&|row| row.section == section);
                shelf(look, main, which, threads, dark)
            })
            .flatten(),
        )
    });
    col()
        .key("sidebar")
        .w(WIDTH)
        .h_full()
        .role("navigation")
        .label("Threads")
        .child(header(look, main))
        .child(search(look, main))
        .child(
            col()
                .key("thread-list")
                .mt(6.0)
                .grow(1.0)
                .min_h(0.0)
                .px(8.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
        .children(shelves)
        .child(connection(look, &main.view.connection))
        .child(environments::switcher(app, main, dark))
        .child(pages_view::footer(look, main))
}

/// The row with the window's buttons on the left (macOS), and the way back and forth.
fn header(look: &Look, main: &Main) -> El {
    let back = main.can_go(true);
    let forward = main.can_go(false);
    row()
        .h(52.0)
        .pl(80.0)
        .pr(12.0)
        .gap(4.0)
        .items_center()
        .window_drag()
        .child(tool(
            look,
            "hide-sidebar",
            &icons::SIDEBAR,
            "Hide sidebar",
            true,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    main.sidebar_hidden = true;
                }
            },
        ))
        .child(text("talia").font(TITLE).color(look.text).px(4.0))
        .child(el().grow(1.0))
        .child(tool(look, "back", &icons::BACK, "Back", back, |app, tx| {
            if let Some(main) = app.main_mut() {
                main.go(true);
                composer::focus(tx);
            }
        }))
        .child(tool(
            look,
            "forward",
            &icons::FORWARD,
            "Forward",
            forward,
            |app, tx| {
                if let Some(main) = app.main_mut() {
                    main.go(false);
                    composer::focus(tx);
                }
            },
        ))
}

fn rail(main: &Main, look: &Look) -> El {
    col()
        .key("sidebar")
        .w(RAIL)
        .h_full()
        .pt(40.0)
        .items_center()
        .window_drag()
        .child(tool(
            look,
            "show-sidebar",
            &icons::SIDEBAR,
            "Show sidebar",
            true,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    main.sidebar_hidden = false;
                }
            },
        ))
        .child(environments::sign(main, look))
}

/// A button that is only its icon.
fn tool(
    look: &Look,
    key: &str,
    sign: &'static Icon,
    name: &str,
    usable: bool,
    press: fn(&mut App, &mut Tx),
) -> El {
    let button = el()
        .key(key)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .role("button")
        .label(name)
        .child(icon(sign, 16.0).color(if usable {
            look.muted
        } else {
            look.muted.alpha(0.4)
        }));
    if usable {
        button.hover_fill(look.hover).on_press(press)
    } else {
        button.aria_disabled(true)
    }
}

fn search(look: &Look, main: &Main) -> El {
    let field = TextInput::new(&main.search)
        .label("Search threads")
        .placeholder("Search")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .clear_button_label("Clear search")
        .on_change(find_view::changed)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => &mut main.search,
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .key(find_view::FIELD)
        .on_key_preview(keyboard_view::search_key)
        .fill(look.panel)
        .radius(8.0);
    let new = tool(
        look,
        "new-thread",
        &icons::SQUARE_PEN,
        "New thread",
        true,
        |app, tx| {
            if let Some(main) = app.main_mut() {
                main.new_thread();
                composer::focus(tx);
            }
        },
    );
    let projects = find_view::scope_button(look, main);
    row()
        .px(8.0)
        .pt(4.0)
        .gap(4.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(field))
        .child(projects)
        .child(new)
}

fn cards(key: &str, threads: Threads, dark: bool) -> El {
    // The shelves of those that rest have a line for each.
    let one_line = threads
        .iter()
        .all(|row| matches!(row.section, Section::Snoozed | Section::Settled));
    let keys = Arc::clone(&threads);
    col()
        .key(key)
        .role("list")
        .growth(GrowthSpec::default())
        .virtual_rows(
            threads.len(),
            if one_line { SLIM_PITCH } else { PITCH },
            move |_: &App, index| {
                let id = keys.get(index).map(|row| row.id.clone());
                id.unwrap_or_default().into()
            },
            move |app: &App, index| {
                let (Some(main), Some(thread)) = (app.main(), threads.get(index)) else {
                    return el();
                };
                let look = app.look(dark);
                let chosen = main.thread_id() == Some(&thread.id);
                let when = if main.is_deleting(&thread.id) {
                    DELETING.to_owned()
                } else {
                    when(thread, app.now)
                };
                let snoozable = thread.can_snooze(app.now);
                // While the times are open from the row's clock, its buttons stay.
                let held = { main.row_menu() }
                    .is_some_and(|(row, _, menu)| menu.only_times && row.id == thread.id);
                let version = (
                    (
                        &thread.title,
                        &thread.project,
                        &thread.provider,
                        &when,
                        &main.environment,
                    ),
                    (
                        thread.shown_state() as u8,
                        thread.section as u8,
                        thread.pinned,
                        (thread.settled, thread.retitling, snoozable, held),
                        one_line,
                        chosen,
                        dark,
                    ),
                );
                // A title that is being written is drawn anew with each letter.
                let renaming = { main.renaming() }.filter(|rename| rename.thread == thread.id);
                let title = match renaming {
                    Some(rename) => title_field(look, &rename.text),
                    None => el(),
                };
                let draw = |title: Option<El>| {
                    if one_line {
                        col()
                            .h(SLIM_PITCH)
                            .py(2.0)
                            .child(slim(look, thread, &when, chosen, title))
                    } else {
                        col().h(PITCH).pt(4.0).child(card(
                            look,
                            &main.environment,
                            thread,
                            &when,
                            chosen,
                            title,
                            Buttons { snoozable, held },
                        ))
                    }
                };
                match renaming {
                    Some(_) => draw(Some(title)),
                    None => memo(&thread.id, version, || draw(None)),
                }
            },
        )
}

/// What a row says while its thread is being deleted.
const DELETING: &str = "Deleting…";

/// What the corner of a card counts: how long the turn has run, how long a snoozed thread sleeps,
/// or how old the newest thing is.
fn when(thread: &ThreadRow, now: Millis) -> String {
    if let Some(snooze) = &thread.snooze {
        return wake_label(snooze.until, now);
    }
    match thread.since {
        Some(since) => working(now - since),
        None => age(thread.at, now),
    }
}

#[derive(Clone, Copy)]
enum Shelf {
    Working,
    Snoozed,
    Settled,
}

/// A heading with the number of threads under it, and them when it is open. It is open as the user
/// left it, else when the open thread is in it.
fn shelf(look: &Look, main: &Main, which: Shelf, threads: Threads, dark: bool) -> Option<[El; 2]> {
    if threads.is_empty() {
        return None;
    }
    let (name, asked) = match which {
        Shelf::Working => ("Working", main.working_open),
        Shelf::Snoozed => ("Snoozed", main.snoozed_open),
        Shelf::Settled => ("Settled", main.settled_open),
    };
    let chosen = threads
        .iter()
        .any(|row| main.thread_id() == Some(row.id.as_str()));
    let open = asked.unwrap_or(chosen);
    let count = threads.len();
    let press: fn(&mut App, &mut Tx) = match (which, open) {
        (Shelf::Working, true) => |app, _| set_shelf(app, Shelf::Working, false),
        (Shelf::Working, false) => |app, _| set_shelf(app, Shelf::Working, true),
        (Shelf::Snoozed, true) => |app, _| set_shelf(app, Shelf::Snoozed, false),
        (Shelf::Snoozed, false) => |app, _| set_shelf(app, Shelf::Snoozed, true),
        (Shelf::Settled, true) => |app, _| set_shelf(app, Shelf::Settled, false),
        (Shelf::Settled, false) => |app, _| set_shelf(app, Shelf::Settled, true),
    };
    let heading = row()
        .key(name)
        .h(33.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .role("button")
        .label(format!("{name}, {count}"))
        .expanded(open)
        .hover_fill(look.hover)
        .on_press(press)
        .child(text(name).font(TINY_MEDIUM).color(look.section).grow(1.0))
        .child(
            text(count.to_string())
                .font(TINY_MEDIUM)
                .color(look.section),
        )
        .children((!open).then(|| icon(&icons::CHEVRON, 12.0).color(look.section)));
    let body = if open {
        let pitch = match which {
            Shelf::Working => PITCH,
            Shelf::Snoozed | Shelf::Settled => SLIM_PITCH,
        };
        #[expect(clippy::cast_precision_loss, reason = "a height in points")]
        let height = (count as f32 * pitch).min(SHELF);
        col()
            .key(format!("{name}-threads"))
            .h(height)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(cards(name, threads, dark))
    } else {
        el()
    };
    Some([heading, body])
}

fn set_shelf(app: &mut App, which: Shelf, open: bool) {
    if let Some(main) = app.main_mut() {
        match which {
            Shelf::Working => main.working_open = Some(open),
            Shelf::Snoozed => main.snoozed_open = Some(open),
            Shelf::Settled => main.settled_open = Some(open),
        }
    }
}

fn surface(look: &Look, row: El, thread: &ThreadRow, chosen: bool) -> El {
    let id = thread.id.clone();
    let (fill, hover) = if chosen {
        (look.card, look.card)
    } else {
        (look.card.alpha(0.0), look.hover)
    };
    let row = row
        .key("card")
        .role("listitem")
        .label(format!(
            "{}, {}",
            thread.title,
            spoken(thread.shown_state())
        ))
        .focus_selected(chosen)
        .hover_group()
        .radius(8.0)
        .fill(fill)
        .hover_fill(hover)
        .on_secondary_press({
            let id = id.clone();
            move |app: &mut App, at: PointerPress, _: &mut Tx| {
                let now = app.now;
                if let Some(main) = app.main_mut() {
                    main.open_row_menu(&id, at, now);
                }
            }
        })
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_thread(&id);
                composer::focus(tx);
            }
        });
    if chosen {
        row.box_shadow(look.raised_shadow)
    } else {
        row
    }
}

/// Project and status, title, and where it runs with which agent.
/// The title as a field, while the thread is being renamed: Return and leaving it keep the words,
/// Escape drops them.
fn title_field(look: &Look, title: &TextEdit) -> El {
    TextInput::new(title)
        .label("Thread title")
        .width(None)
        .height(22.0)
        .text_style(SMALL)
        .select_all_on_focus(true)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.renaming_text() {
                Some(text) => text,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.commit_rename();
                composer::focus(tx);
            }
        })
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape && let Some(main) = app.main_mut() {
                main.cancel_rename();
                composer::focus(tx);
            }
            escape
        })
        .build(&look.kit)
        .key(RENAME)
        .fill(look.panel)
        .radius(6.0)
        .grow(1.0)
        .on_focus_change(|app: &mut App, focused, _: &mut Tx| {
            if !focused && let Some(main) = app.main_mut() {
                main.commit_rename();
            }
        })
}

/// What the buttons of a row depend on.
#[derive(Clone, Copy)]
struct Buttons {
    snoozable: bool,
    /// They stay without the pointer.
    held: bool,
}

fn card(
    look: &Look,
    environment: &str,
    thread: &ThreadRow,
    when: &str,
    chosen: bool,
    field: Option<El>,
    Buttons { snoozable, held }: Buttons,
) -> El {
    // A title the user need not look at now is lighter (`shouldRecedeThreadListRow`).
    let receded = !chosen
        && !matches!(thread.shown_state(), ThreadState::NeedsInput)
        && !matches!(
            thread.shown_state(),
            ThreadState::Completed | ThreadState::Failed
        );
    let (font, ink) = if receded {
        (BODY, look.title.alpha(0.75))
    } else {
        (TITLE, look.title)
    };
    // While the server writes it another.
    let ink = if thread.retitling { look.muted } else { ink };
    let top = row()
        .h(20.0)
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
        .children(thread.pinned.then(|| unpin(look, &thread.id)))
        // Over how the thread is doing: it is on its way out.
        .child({
            let corner = corner(
                look,
                if when == DELETING {
                    ThreadState::Idle
                } else {
                    thread.shown_state()
                },
                when,
            );
            if held {
                corner.opacity(0.0)
            } else {
                corner.group_opacity(1.0, 0.0)
            }
        });
    // Over the corner, and as much of the line as they need, under the pointer and while the
    // keyboard is in the row, which a press of the pointer alone does not count as.
    let top = el()
        .h(20.0)
        .child(top.w_full())
        .children((when != DELETING).then(|| {
            let buttons = row()
                .absolute(0.0, 0.0)
                .w_full()
                .h(20.0)
                .justify_end()
                .child(actions(look, thread, snoozable));
            if held {
                buttons
            } else {
                buttons.group_opacity(0.0, 1.0)
            }
        }));
    let agent = if thread.provider == "claudeAgent" {
        icon(&icons::CLAUDE, 12.0).color(look.claude.alpha(0.6))
    } else {
        icon(&icons::AGENT, 12.0).color(look.muted)
    };
    let body = col()
        .h(CARD)
        .px(10.0)
        .py(8.0)
        .child(top)
        .child(
            row().mt(4.0).h(20.0).items_center().child(match field {
                Some(field) => field,
                None => text(thread.title.as_str())
                    .font(font)
                    .color(ink)
                    .grow(1.0)
                    .truncate(),
            }),
        )
        .child(
            row()
                .mt(2.0)
                .h(16.0)
                .gap(6.0)
                .items_center()
                .child(icon(&icons::CLOUD, 14.0).color(look.muted))
                .child(
                    text(environment)
                        .font(TINY)
                        .color(look.muted)
                        .grow(1.0)
                        .truncate(),
                )
                .child(agent),
        );
    surface(look, body, thread, chosen)
}

/// "Snooze thread" and "Settle" on a card (`SidebarThreadRow`).
fn actions(look: &Look, thread: &ThreadRow, snoozable: bool) -> El {
    let id = thread.id.clone();
    let snooze = snoozable.then(|| {
        small(look, "row-snooze", "Snooze thread")
            .w(20.0)
            .child(icon(&icons::CLOCK, 12.0).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                // From the keyboard there is no point to open at: beside the list's head.
                let at = tx
                    .press_point()
                    .map_or((24.0, 120.0), |point| (point.window_x, point.window_y));
                let now = app.now;
                if let Some(main) = app.main_mut() {
                    main.open_snooze_menu(&id, at, now);
                }
            })
    });
    let settle = (!thread.settled).then(|| {
        small(look, "row-settle", "Settle thread")
            .gap(4.0)
            .px(6.0)
            .child(icon(&icons::CHECK, 12.0).color(look.muted))
            .child(text("Settle").font(TINY).color(look.muted))
            .on_press(row_entry(&thread.id, RowAction::Settle))
    });
    row()
        .gap(2.0)
        .radius(6.0)
        .fill(look.raised)
        .children(snooze)
        .children(settle)
}

/// "Un-settle thread" or "Wake thread now", where a line says how old or how long asleep.
fn slim_action(look: &Look, thread: &ThreadRow) -> Option<El> {
    let (words, sign, action) = match thread.section {
        Section::Snoozed => ("Wake thread now", &icons::ALARM_OFF, RowAction::Wake),
        Section::Settled => ("Un-settle thread", &icons::UNDO, RowAction::Unsettle),
        _ => return None,
    };
    let button = small(look, "row-back", words)
        .w(20.0)
        .fill(look.raised)
        .child(icon(sign, 14.0).color(look.muted))
        .on_press(row_entry(&thread.id, action));
    Some(button)
}

fn small(look: &Look, key: &str, words: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(words)
        .center()
        .h(20.0)
        .radius(4.0)
        .hover_fill(look.hover)
}

fn row_entry(thread: &str, action: RowAction) -> impl Fn(&mut App) + 'static {
    let id = thread.to_owned();
    move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.row_action(&id, action);
        }
    }
}

/// The mark of a pinned thread, which takes it off again (`SidebarThreadRow`).
fn unpin(look: &Look, thread: &str) -> El {
    let id = thread.to_owned();
    row()
        .key("unpin")
        .role("button")
        .focusable(true)
        .label("Unpin thread")
        .center()
        .w(16.0)
        .h(16.0)
        .radius(4.0)
        .hover_fill(look.hover)
        .child(icon(&icons::PIN, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.row_action(&id, RowAction::Unpin);
            }
        })
}

fn slim(look: &Look, thread: &ThreadRow, when: &str, chosen: bool, field: Option<El>) -> El {
    let (font, ink) = if chosen {
        (TITLE, look.title)
    } else {
        (BODY, look.muted)
    };
    let line = row()
        .h(SLIM)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .child(badge(look, &thread.project))
        .child(match field {
            Some(field) => field,
            None => text(thread.title.as_str())
                .font(font)
                .color(if thread.retitling { look.faint } else { ink })
                .grow(1.0)
                .truncate(),
        })
        .child(
            match slim_action(look, thread).filter(|_| when != DELETING) {
                Some(button) => el()
                    .min_w(20.0)
                    .child(
                        row()
                            .h(20.0)
                            .items_center()
                            .justify_end()
                            .group_opacity(1.0, 0.0)
                            .child(text(when).font(TINY).color(look.faint)),
                    )
                    .child(
                        row()
                            .absolute(0.0, 0.0)
                            .w_full()
                            .justify_end()
                            .group_opacity(0.0, 1.0)
                            .child(button),
                    ),
                None => text(when).font(TINY).color(look.faint),
            },
        );
    surface(look, line, thread, chosen)
}

/// The status, where one is due, in place of the age.
fn corner(look: &Look, state: ThreadState, when: &str) -> El {
    let (color, sign, words) = match state {
        ThreadState::NeedsApproval => (look.waiting, &icons::APPROVAL, "Approval"),
        ThreadState::NeedsInput => (look.working, &icons::NOTICE, "Input"),
        ThreadState::Working => (look.working, &icons::RUNNING, "Working"),
        ThreadState::Starting => (look.working, &icons::RUNNING, "Setting up"),
        ThreadState::Failed => (look.failed, &icons::FAILED, "Failed"),
        ThreadState::Woke => (look.working, &icons::ALARM, "Woke"),
        ThreadState::Completed => (look.done, &icons::DONE, "Done"),
        ThreadState::Idle => return text(when).font(TINY).color(look.faint),
    };
    let sign = icon(sign, 14.0).color(color);
    row()
        .gap(4.0)
        .items_center()
        .child(if state == ThreadState::Working {
            sign.cycle(PULSE)
        } else {
            sign
        })
        .child(text(words).font(TINY_MEDIUM).color(color))
        .children(
            (state == ThreadState::Working).then(|| text(when).font(TINY_MEDIUM).color(color)),
        )
}

/// Two letters on a tile of the project's colour, the web app's both (`deriveProjectIdentity`).
pub fn badge(look: &Look, project: &str) -> El {
    let ink = look.project(colour(project));
    el().size(16.0, 16.0)
        .radius(4.0)
        .center()
        .fill(ink.alpha(0.14))
        .child(text(monogram(project)).font(BADGE.mono()).color(ink))
}

/// `projectMonogram`, but by characters, not by the clusters of the scripts that join them.
fn monogram(name: &str) -> String {
    let mut words = name
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let Some(first) = words.next() else {
        return "PR".to_owned();
    };
    let mut letters = first.chars();
    let one = letters.next().unwrap_or('P');
    // One ideograph or syllable block already reads as a mark.
    if matches!(one, '\u{1100}'..='\u{11ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
    {
        return one.to_string();
    }
    let two = letters
        .find(|letter| letter.is_numeric())
        .or_else(|| words.next_back().and_then(|word| word.chars().next()))
        .or_else(|| first.chars().next_back())
        .unwrap_or(one);
    [one, two]
        .map(|letter| letter.to_uppercase().next().unwrap_or(letter))
        .iter()
        .collect()
}

/// Which of the web app's eighteen colours, by the name (`projectColor`).
fn colour(name: &str) -> usize {
    let name = name.trim().to_lowercase();
    let seed = if name.is_empty() { "project" } else { &name };
    seed.chars()
        .fold(0, |index, letter| (index * 31 + letter as usize) % 18)
}

fn spoken(state: ThreadState) -> &'static str {
    match state {
        ThreadState::NeedsApproval => "pending approval",
        ThreadState::NeedsInput => "awaiting input",
        ThreadState::Working => "working",
        ThreadState::Starting => "connecting",
        ThreadState::Failed => "failed",
        ThreadState::Woke => "woke from snooze",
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
        // Waiting may never end: a server that moved, or a certificate that stays wrong.
        Connection::Waiting { reason, .. } => line(
            "Not connected",
            reason,
            Some(
                row()
                    .gap(6.0)
                    .child(button(look, "retry", "Try now", |app, _| {
                        if let Some(main) = app.main_mut() {
                            main.act(talia_native_client::Action::RetryNow);
                        }
                    }))
                    .child(button(look, "pair-again", "Pair again", |app, _| {
                        app.add_machine();
                    })),
            ),
        ),
        Connection::Blocked { reason, pair_again } => line(
            "Not connected",
            reason,
            Some(if *pair_again {
                button(look, "pair-again", "Pair again", |app, _| app.add_machine())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_has_the_web_apps_letters_and_colour() {
        let names = ["Lighthouse", "Harbour map", "Keeper log", "go2", "x", ""];
        assert_eq!(names.map(monogram), ["LE", "HM", "KL", "G2", "XX", "PR"]);
        // Sky and red, as the web app paints these two.
        assert_eq!([colour("Lighthouse"), colour("Harbour map")], [10, 1]);
    }
}
