//! The parts of the details card: dev servers, automations, tasks, repositories, load, context: what is drawn.

use rune::{
    Color, Cursor, Drag, El, Icon, Key, KeyEvent, Mods, Phase, Tx, col, el, icon, row, text,
};
use rune_kit::{Menu, MenuItem};
use talia_native_client::browser::LocalServer;
use talia_native_client::details_card::automations;
use talia_native_client::details_card::load::{Gauge, Level};
use talia_native_client::details_card::tasks::{Progress, Step};
use talia_native_client::details_card::{items, segments, tokens};
use talia_native_client::scheduled::{Run, Task};
use talia_native_client::time::{Millis, duration};
use talia_native_client::wire::ContextUsage;

use crate::app::details_card::{PAGE, SERVERS};
use crate::app::notices::Notice;
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::composer;
use crate::diff_stat::grouped;
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::{pane_view, settings_page};

/// The title of a section of the card, which folds it where `fold` says so.
pub(crate) fn heading(look: &Look, title: &'static str) -> El {
    row()
        .h(28.0)
        .pl(12.0)
        .pr(4.0)
        .items_center()
        .radius(8.0)
        .grow(1.0)
        .child(text(title).font(TITLE).color(look.muted).grow(1.0))
}

/// The rows of a section, under its heading.
pub(crate) fn section_body() -> El {
    col().key("section-body").px(3.0)
}

/// A section of the card: its heading, which closes it, what stands beside the heading, and
/// what it holds.
pub(crate) fn section(
    look: &Look,
    main: &Main,
    title: &'static str,
    summary: String,
    action: Option<El>,
    body: Vec<El>,
) -> El {
    let closed = main.section_closed(title);
    let head = heading(look, title)
        .key("section-heading")
        .role("button")
        .focusable(true)
        .label(if summary.is_empty() {
            title.to_owned()
        } else {
            format!("{title}, {summary}")
        })
        .expanded(!closed)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_section(title);
            }
        })
        .child(text(summary).font(TINY).color(look.muted));
    let body = (!closed).then(|| section_body().children(body));
    col()
        .key(format!("section-{title}"))
        .role("group")
        .label(title)
        .child(row().items_center().child(head).children(action))
        .children(body)
}

/// The dev servers that the thread's terminals and agent run; none while none runs.
pub fn servers(look: &Look, main: &Main) -> Option<El> {
    let listed = main.thread_servers();
    if listed.is_empty() {
        return None;
    }
    let shown = main.servers_shown();
    let mut rows: Vec<El> = { listed.iter() }
        .take(shown)
        .map(|server| server_row(look, main, server))
        .collect();
    if main.check_failed() {
        rows.push(check_again(look));
    }
    if listed.len() > PAGE {
        let hidden = listed.len().saturating_sub(shown);
        rows.push(more(
            look,
            "servers-more",
            hidden.min(PAGE),
            hidden == 0,
            Main::more_servers,
        ));
    }
    let summary = format!("{} running", listed.len());
    Some(section(look, main, SERVERS, summary, None, rows))
}

/// The agent's latest task list: the step it is on, or all of them.
pub fn tasks(look: &Look, main: &Main) -> Option<El> {
    let steps = main.tasks()?;
    let listed = main.tasks_listed();
    let done = { steps.iter() }
        .filter(|step| step.status == Progress::Completed)
        .count();
    let current = [Progress::Running, Progress::Pending]
        .iter()
        .find_map(|wanted| steps.iter().find(|step| step.status == *wanted));
    let rows: Vec<El> = if listed {
        steps.iter().map(|step| step_row(look, step)).collect()
    } else if let Some(step) = current {
        vec![step_row(look, step)]
    } else {
        vec![
            row()
                .px(10.0)
                .py(4.0)
                .child(text("All done").font(TINY).color(look.faint)),
        ]
    };
    let body = col()
        .key("tasks-list")
        .role("list")
        .max_h(192.0)
        .scroll(crate::issues_view::scrolls())
        .children(rows);
    let count = format!("{done}/{}", steps.len());
    let words = if listed { "Collapse" } else { "Expand" };
    let ink = if done == steps.len() {
        look.done
    } else {
        look.muted
    };
    let sign = if listed {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let more = row()
        .key("tasks-all")
        .role("button")
        .focusable(true)
        .label(format!(
            "{words} tasks, {done} of {} completed",
            steps.len()
        ))
        .expanded(listed)
        .h(28.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .child(text(count).font(TINY_MEDIUM).color(ink))
        .child(icon(sign, 12.0).color(look.muted))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_tasks();
            }
        });
    Some(section(
        look,
        main,
        "Tasks",
        String::new(),
        Some(more),
        vec![body],
    ))
}

fn step_row(look: &Look, step: &Step) -> El {
    let (sign, sign_ink, ink) = match step.status {
        Progress::Completed => (&icons::CHECK, look.done, look.faint),
        Progress::Running => (&icons::CIRCLE_DOT, look.link, look.text),
        Progress::Pending => (&icons::CIRCLE, look.faint, look.muted),
    };
    let took = step
        .duration_ms
        .map(|took| duration(i64::try_from(took).unwrap_or(i64::MAX)));
    let name = format!("{}: {}", step.status.label(), step.text);
    row()
        .key(format!("task:{}", step.id))
        .role("listitem")
        .label(
            took.as_ref()
                .map_or_else(|| name.clone(), |took| format!("{name}, {took}")),
        )
        .px(10.0)
        .py(4.0)
        .gap(8.0)
        .items_start()
        .child(
            el().size(14.0, 16.0)
                .center()
                .child(icon(sign, 14.0).color(sign_ink)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(step.text.clone()).font(TINY).color(ink).wrap()),
        )
        .children(took.map(|took| text(took).font(TINY).color(look.faint)))
}

/// The grip in a block's left margin, which moves it: dragged, or picked up by Space or Enter,
/// moved by the arrows and put down again. Escape puts it back.
pub fn grip(look: &Look, main: &Main, block: &'static str, top: f32) -> El {
    let name = items::BLOCKS
        .iter()
        .find(|(id, _)| *id == block)
        .map_or(block, |(_, name)| *name);
    let carried = main.card_carried().filter(|(one, _)| *one == block);
    let label = match carried {
        Some((_, over)) if over != block => {
            let under = items::BLOCKS.iter().find(|(id, _)| *id == over);
            format!(
                "Move {name}, over {}",
                under.map_or(over, |(_, name)| *name)
            )
        }
        Some(_) => format!("Move {name}, picked up"),
        None => format!("Move {name}"),
    };
    let grip = el()
        .key("grip")
        // Beside the rows, so that it never covers a row's sign.
        .absolute(0.0, top)
        .size(crate::panel::GRIP, 28.0)
        .center()
        .role("button")
        .label(label)
        .focusable(true)
        .cursor(Cursor::Grab)
        .child(icon(&icons::GRIP, 11.0).color(look.muted))
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            match drag.phase {
                Phase::Down => main.pick_up_block(block),
                Phase::Move => {
                    if let Some([_, at, _, _]) = main.card_block_at(block) {
                        main.carry_block_to(at + top + drag.start_y + drag.dy);
                    }
                }
                Phase::Up => main.put_down_block(!drag.cancelled()),
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            let carried = main.card_carried().is_some_and(|(one, _)| one == block);
            let space = matches!(&event.key, Key::Text(text) if text == " ");
            match event.key {
                Key::Up | Key::Down if carried => {
                    main.carry_block_on(event.key == Key::Down);
                }
                Key::Escape if carried => main.put_down_block(false),
                _ if (space || event.key == Key::Enter) && !tx.key_repeat() => {
                    if carried {
                        main.put_down_block(true);
                    } else {
                        main.pick_up_block(block);
                    }
                }
                _ => return false,
            }
            true
        });
    if carried.is_some() {
        grip
    } else {
        grip.group_opacity(0.0, 1.0)
    }
}

/// What a card with nothing on it offers.
pub fn choose_parts(look: &Look) -> El {
    let words = "Choose what to show";
    row()
        .key("card-choose")
        .role("button")
        .focusable(true)
        .label(words)
        .h(28.0)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .hover_fill(look.hover)
        .child(icon(&icons::SLIDERS, 14.0).color(look.muted))
        .child(text(words).font(SMALL_MEDIUM).color(look.text))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_card_menu(None);
            }
        })
}

/// The menu that chooses what the card shows (`ThreadDetailsItemsMenu.tsx`). Opened by the card's
/// own button it stands where that button is: at the top of the right column.
pub fn menu(app: &App, main: &Main, dark: bool, window: (f32, f32), layer: &mut Vec<El>) {
    let Some(at) = main.card_menu() else {
        return;
    };
    let (x, y) = at.unwrap_or((window.0 - 260.0, 90.0));
    let mut menu = Menu::new("card-items")
        .label("Thread details")
        .at(x, y)
        .open(true)
        .focus_return(pane_view::way_back(main, composer::FIELD))
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_card_menu();
            }
        });
    menu = items_menu(menu, main, Main::close_card_menu);
    menu.build_overlay(&app.look(dark).kit, layer);
}

/// The card's items, each to show or not, and the way back: the same on the card and in Settings.
pub(crate) fn items_menu(menu: Menu, main: &Main, close: fn(&mut Main)) -> Menu {
    let mut menu = menu.group_label("Show in thread details");
    for (id, label, shown) in main.details_items() {
        let item = MenuItem::new(label)
            .key(format!("card-item-{id}"))
            .checked(shown)
            .close_on_select(false)
            .on_select(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    let shown = main.card_shows(id);
                    main.show_on_card(id, !shown);
                }
            });
        menu = menu.item(item);
    }
    let reset = MenuItem::new("Reset to default")
        .key("card-items-reset")
        .aria_disabled(main.card_is_first())
        .on_select(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.reset_card();
                close(main);
            }
        });
    menu.separator().item(reset)
}

/// Nothing can be opened or stopped while it is not known what this device may do.
fn check_again(look: &Look) -> El {
    let words = "Could not check what this device may do here. Try again";
    row()
        .key("servers-check")
        .role("button")
        .focusable(true)
        .label(words)
        .px(10.0)
        .py(5.0)
        .radius(7.0)
        .hover_fill(look.hover)
        .child(text(words).font(TINY).color(look.muted).grow(1.0))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.check_again();
            }
        })
}

/// "Show more" under a list that is cut short, and "Show less" under all of it.
pub(crate) fn more(
    look: &Look,
    key: &'static str,
    remaining: usize,
    expanded: bool,
    press: fn(&mut Main),
) -> El {
    let (sign, words) = if expanded {
        (&icons::CHEVRON_UP, "Show less".to_owned())
    } else {
        (&icons::CHEVRON_DOWN, format!("Show {remaining} more"))
    };
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(words.clone())
        .expanded(expanded)
        .h(28.0)
        .px(10.0)
        .gap(10.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
        .child(text(words).font(TINY).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

/// Opens it in the browser tab, or `outside` in the system's browser.
fn open(port: u16, url: String, outside: bool) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app: &mut App, tx: &mut Tx| {
        let Some(main) = app.main_mut() else { return };
        if let Some(address) = main.open_server(port, &url, outside)
            && tx.open_url(&address).is_err()
        {
            main.notify(Notice::error("Unable to open in browser").text(address));
        }
    }
}

fn server_row(look: &Look, main: &Main, server: &LocalServer) -> El {
    let port = server.port;
    let address = format!("localhost:{port}");
    let subtitle = match main.forwarded_to(port) {
        Some(local) => format!("Forwarded to :{local}"),
        None => server.process.clone().unwrap_or_else(|| {
            let who = if server.terminal_thread.is_none() {
                "Agent"
            } else {
                "Terminal"
            };
            who.to_owned()
        }),
    };
    let dot = el()
        .absolute(11.0, -1.0)
        .size(6.0, 6.0)
        .radius(3.0)
        .fill(look.done);
    let sign = el()
        .size(16.0, 16.0)
        .child(icon(&icons::GLOBE, 16.0).color(look.muted))
        .child(dot);
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(address.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
        .child(
            text(subtitle.clone())
                .font(TINY)
                .color(look.muted)
                .truncate(),
        );
    let help = if main.browser_supported() {
        if cfg!(target_os = "macos") {
            "Open in the browser panel. ⌘-click for your browser."
        } else {
            "Open in the browser panel. Ctrl-click for your browser."
        }
    } else if main.may_come_to_forward() {
        // The press opens a port of this machine that stays open: it says so.
        "Open in your browser. The port is forwarded to this machine until you stop it."
    } else {
        "Open in your browser."
    };
    let mut press = row()
        .key("open-server")
        .role("button")
        .label(format!("{address} {subtitle}"))
        .help(help)
        .grow(1.0)
        .min_w(0.0)
        .px(10.0)
        .py(5.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .child(sign)
        .child(words);
    press = if main.may_open_servers() {
        press
            .focusable(true)
            .hover_fill(look.hover)
            .on_press(open(port, server.url.clone(), false))
            .on_press_with(Mods::CMD, open(port, server.url.clone(), true))
            .on_middle_press(open(port, server.url.clone(), true))
    } else {
        press.disabled(true).opacity(0.5)
    };
    row()
        .key(format!("server:{:?}:{}", server.pid, server.address()))
        .items_center()
        .pr(4.0)
        .child(press)
        .children(
            // A forward that stands can be stopped, whether another can be made or not.
            (main.can_forward() || main.forwarded_to(port).is_some() || main.is_forwarding(port))
                .then(|| forward_button(look, main, port, &address)),
        )
        .children(
            server
                .pid
                .filter(|_| main.may_stop_server(server))
                .map(|pid| stop_button(look, main, pid, port, &address)),
        )
}

fn action(key: &str, name: String, busy: bool, sign: &'static Icon, ink: Color, look: &Look) -> El {
    let drawn = if busy {
        look.spinner(14.0, look.muted)
    } else {
        icon(sign, 14.0).color(ink)
    };
    el().key(key.to_owned())
        .role("button")
        .label(name)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .child(drawn)
}

fn forward_button(look: &Look, main: &Main, port: u16, address: &str) -> El {
    let local = main.forwarded_to(port);
    let is_begun = main.is_forwarding(port);
    let (name, help, ink) = match local {
        None if is_begun => (
            format!("Stop forwarding {address}"),
            "Forwarding to this machine. Click to stop.".to_owned(),
            look.muted,
        ),
        Some(local) => (
            format!("Stop forwarding {address}"),
            format!("Forwarded to localhost:{local} on this machine. Click to stop."),
            look.link,
        ),
        None => (
            format!("Forward {address} to this machine"),
            "Forward to this machine, for any app here".to_owned(),
            look.muted,
        ),
    };
    let button = action("forward-server", name, is_begun, &icons::PLUG, ink, look);
    button
        .checked(local.is_some())
        .help(help)
        .focusable(true)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            let Some(main) = app.main_mut() else { return };
            if main.forwarded_to(port).is_some() || main.is_forwarding(port) {
                main.stop_forwarding(port);
            } else {
                main.forward_port(port, None);
            }
        })
}

fn stop_button(look: &Look, main: &Main, pid: u32, port: u16, address: &str) -> El {
    let stopping = main.stopping_server();
    let button = action(
        "stop-server",
        format!("Stop {address}"),
        stopping == Some((pid, port)),
        &icons::STOP,
        look.muted,
        look,
    )
    .help("Stop server");
    if stopping.is_some() {
        return button.disabled(true);
    }
    button
        .focusable(true)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.stop_server(pid, port);
            }
        })
}

/// CPU, memory and disk of the machine the thread runs on; none until it has said.
pub fn load(look: &Look, main: &Main) -> Option<El> {
    let gauges = main.load_gauges()?;
    let rows = gauges.iter().map(|one| gauge_row(look, one)).collect();
    Some(section(
        look,
        main,
        "Machine load",
        String::new(),
        None,
        rows,
    ))
}

fn gauge_row(look: &Look, gauge: &Gauge) -> El {
    let (sign, key) = match gauge.name {
        "CPU" => (&icons::CPU, "load-cpu"),
        "Memory" => (&icons::MEMORY, "load-memory"),
        "Disk" => (&icons::HARD_DRIVE, "load-disk"),
        _ => (&icons::ARROWS_DOWN_UP, "load-io"),
    };
    let warns = match gauge.level {
        Level::None => None,
        Level::Elevated => Some(look.waiting),
        Level::Severe => Some(look.failed),
    };
    let bar = gauge.fill.map(|fill| {
        #[expect(clippy::cast_precision_loss, reason = "a percentage")]
        let part = fill as f32 / 100.0;
        row()
            .grow(1.0)
            .h(4.0)
            .clip_rounded(2.0)
            .fill(look.text.alpha(0.1))
            .child(
                el().w_frac(part)
                    .h(4.0)
                    .fill(warns.unwrap_or_else(|| look.text.alpha(0.6))),
            )
    });
    let value = row().justify_end().child(
        text(gauge.value.clone())
            .font(TINY)
            .color(warns.unwrap_or(look.muted)),
    );
    // Without a bar, what it says takes the bar's room too.
    let value = if bar.is_some() {
        value.w(VALUE)
    } else {
        value.grow(1.0)
    };
    row()
        .key(key)
        .role("group")
        .label(format!("{}: {}", gauge.name, gauge.said))
        .help(gauge.told.clone())
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .child(icon(sign, 16.0).color(look.muted))
        .child(
            row()
                .w(52.0)
                .child(text(gauge.name).font(SMALL_MEDIUM).color(look.title)),
        )
        .children(bar)
        .child(value)
}

/// The width of what a gauge says, so the bars end on one edge.
const VALUE: f32 = 104.0;

/// The scheduled tasks whose runs go to this thread; none without one, unless the list cannot be
/// had.
pub fn automations(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let bound = main.automations();
    let lost = main.scheduled_lost();
    if bound.is_empty() && lost.is_none() {
        return None;
    }
    let listed = main.automations_listed();
    let shown = if listed {
        bound.len()
    } else {
        bound.len().min(PAGE)
    };
    let zone = main.scheduled().and_then(|list| list.zone.as_deref());
    let mut rows: Vec<El> = { bound.iter() }
        .take(shown)
        .map(|task| automation_row(look, main, task, zone, now))
        .collect();
    if bound.len() > PAGE {
        let hidden = bound.len() - shown;
        rows.push(more(
            look,
            "automations-more",
            hidden,
            listed,
            Main::toggle_automations,
        ));
    }
    if let Some(why) = lost {
        let words = format!("Could not load automations: {why}");
        rows.push(
            col()
                .px(10.0)
                .py(4.0)
                .child(text(words).font(TINY).color(look.failed).wrap()),
        );
    }
    let manage = row()
        .key("automations-manage")
        .role("button")
        .focusable(true)
        .label("Manage scheduled tasks")
        .help("Manage scheduled tasks")
        .size(28.0, 28.0)
        .center()
        .radius(7.0)
        .hover_fill(look.hover)
        .child(icon(&icons::SLIDERS, 14.0).color(look.muted))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_settings(Page::Scheduled);
            }
        });
    let summary = automations::summary(&bound, now);
    Some(section(
        look,
        main,
        "Automations",
        summary,
        Some(manage),
        rows,
    ))
}

fn automation_row(look: &Look, main: &Main, task: &Task, zone: Option<&str>, now: Millis) -> El {
    let title = task.title.clone();
    let subtitle = automations::subtitle(task, zone, now);
    let dot = task.enabled.then(|| {
        let tone = match task.run {
            Run::Never => look.muted,
            Run::Queued => look.waiting,
            Run::Running => look.link,
            Run::Succeeded => look.done,
            Run::Failed => look.failed,
        };
        el().absolute(11.0, -1.0)
            .size(6.0, 6.0)
            .radius(3.0)
            .fill(tone)
    });
    let sign = el()
        .size(16.0, 16.0)
        .child(icon(&icons::CALENDAR_CLOCK, 16.0).color(look.muted))
        .children(dot);
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(title.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
        .child(
            text(subtitle.clone())
                .font(TINY)
                .color(look.muted)
                .truncate(),
        );
    let id = task.id.clone();
    let state = task.run.label().filter(|_| task.enabled);
    let said = state.map_or_else(
        || format!("Edit {title}, {subtitle}"),
        |state| format!("Edit {title}, {subtitle}, last run: {state}"),
    );
    let edit = row()
        .key("automation-edit")
        .role("button")
        .focusable(true)
        .label(said)
        .grow(1.0)
        .min_w(0.0)
        .px(10.0)
        .py(3.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .child(sign)
        .child(words)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_task(&id);
            }
        });
    let free = main.may_operate() && !main.automations_busy();
    let run = automations::runs_by_hand(task).then(|| {
        let id = task.id.clone();
        let button = row()
            .key("automation-run")
            .role("button")
            .label(format!("Run {title} now"))
            .help("Run now")
            .size(28.0, 28.0)
            .center()
            .radius(7.0)
            .child(icon(&icons::PLAY, 14.0).color(look.muted));
        if free && !automations::under_way(task) {
            button
                .focusable(true)
                .hover_fill(look.hover)
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.run_automation(&id);
                    }
                })
        } else {
            button.disabled(true)
        }
    });
    let words = if task.enabled { "Pause" } else { "Resume" };
    let mut toggle = settings_page::switch(look, task.enabled)
        .key("automation-enabled")
        .label(format!("{words} {title}"));
    if free {
        let id = task.id.clone();
        let enabled = task.enabled;
        toggle = toggle.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.switch_automation(&id, !enabled);
            }
        });
    } else {
        toggle = toggle.disabled(true);
    }
    row()
        .key(format!("automation:{}", task.id))
        .min_h(36.0)
        .pr(6.0)
        .gap(2.0)
        .items_center()
        .child(edit)
        .children(run)
        .child(toggle)
}

/// How full the context is: a bar of what fills it and a percentage, the number of tokens when the
/// agent does not say how many fit, or that it has said nothing. A press lists the parts. The
/// button that compacts stands beside the row.
pub fn context(look: &Look, main: &Main, usage: Option<ContextUsage>) -> El {
    let max = usage
        .and_then(|usage| usage.max_tokens)
        .filter(|max| *max > 0);
    #[expect(clippy::cast_precision_loss, reason = "shares of a few pixels")]
    let used = usage
        .zip(max)
        .map(|(usage, max)| (usage.used_tokens as f32 / max as f32).min(1.0));
    let words = match (used, usage) {
        (Some(used), _) => format!("{}%", (used * 100.0).round()),
        (None, Some(usage)) => tokens(usage.used_tokens),
        (None, None) => "N/A".to_owned(),
    };
    let label = match usage {
        None => "Context: N/A. The provider has not reported context usage.".to_owned(),
        Some(usage) => match max {
            Some(max) => format!(
                "Context: {} / {} tokens, {words} used",
                tokens(usage.used_tokens),
                tokens(max)
            ),
            None => format!("Context: {words} tokens used"),
        },
    };
    let mut help = vec![label.clone()];
    if let Some(usage) = usage {
        help.extend(max.map(|max| {
            let used = grouped(usage.used_tokens);
            format!("{used} of {} tokens", grouped(max))
        }));
        help.extend(usage.input_tokens.map(|input| {
            let cached = usage.cached_input_tokens.filter(|cached| *cached > 0);
            let cached = cached.map(|cached| format!(", {} cached", grouped(cached)));
            format!("Input: {}{}", grouped(input), cached.unwrap_or_default())
        }));
        let output = usage.output_tokens;
        help.extend(output.map(|output| format!("Output: {}", grouped(output))));
    }
    let parts = usage.map(|usage| segments(&usage)).unwrap_or_default();
    let shown = usage.is_some() && main.breakdown_shown();
    // It takes the width the words leave it.
    let bar = used.map(|used| {
        #[expect(clippy::cast_precision_loss, reason = "shares of a few pixels")]
        let pieces = parts.iter().enumerate().map(|(index, (name, count))| {
            el().grow(*count as f32)
                .flex_basis(0.0)
                .min_w(2.0)
                .h(4.0)
                .fill(look.text.alpha(tone(name, index)))
        });
        let filled = (used > 0.0).then(|| {
            row()
                .grow(used)
                .flex_basis(0.0)
                .min_w(0.0)
                .gap(1.0)
                .children(pieces.collect::<Vec<_>>())
        });
        row()
            .key("context-bar")
            .grow(1.0)
            .min_w(24.0)
            .h(4.0)
            .clip_rounded(2.0)
            .fill(look.text.alpha(0.1))
            .children(filled)
            .child(el().grow(1.0 - used).flex_basis(0.0))
    });
    let ink = match used {
        Some(used) if used >= 0.9 => look.failed,
        Some(used) if used >= 0.8 => look.waiting,
        _ => look.muted,
    };
    let rest = bar.is_none().then(|| el().grow(1.0));
    let measure = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .children(bar)
        .children(rest)
        .child(text(words).font(SMALL_MEDIUM).color(ink));
    let mut head = row()
        .key("context-parts")
        .grow(1.0)
        .min_w(0.0)
        .h(28.0)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .label(label)
        .help(help.join("\n"))
        .child(icon(&icons::GAUGE, 16.0).color(look.muted))
        .child(text("Context").font(SMALL_MEDIUM).color(look.title))
        .child(measure);
    if usage.is_some() {
        head = head
            .role("button")
            .focusable(true)
            .expanded(shown)
            .hover_fill(look.hover)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_breakdown();
                }
            });
    }
    let list = usage.filter(|_| shown).map(|usage| {
        let line = |name: &str, color: Color, value: String| {
            row()
                .h(32.0)
                .gap(10.0)
                .items_center()
                .label(format!("{name}: {value}"))
                .child(
                    el().size(16.0, 16.0)
                        .center()
                        .child(el().w(8.0).h(8.0).radius(2.0).fill(color)),
                )
                .child(text(name).font(TINY).color(look.title).grow(1.0))
                .child(text(value).font(TINY.mono()).color(look.muted))
        };
        let parts = parts.iter().enumerate().map(|(index, (name, count))| {
            line(name, look.text.alpha(tone(name, index)), grouped(*count))
        });
        let (name, total) = match max {
            Some(max) => (
                "Used / max",
                format!("{} / {}", grouped(usage.used_tokens), grouped(max)),
            ),
            None => ("Used", grouped(usage.used_tokens)),
        };
        col()
            .key("context-breakdown")
            .role("group")
            .label("Context breakdown")
            .pl(10.0)
            .pr(4.0)
            .children(parts.collect::<Vec<_>>())
            .child(line(name, Color::BLACK.alpha(0.0), total))
    });
    col()
        .key("context")
        .child(
            row()
                .items_center()
                .gap(4.0)
                .child(head)
                .children(usage.map(|_| crate::panel::compacts(look, main))),
        )
        .children(list)
}

/// How strongly a part of the context is drawn: from strong to faint down the list.
fn tone(name: &str, index: usize) -> f32 {
    const BY_PLACE: [f32; 7] = [0.80, 0.64, 0.50, 0.40, 0.32, 0.26, 0.20];
    match name {
        "Cached input" | "Other context" | "Used context" => 0.80,
        "New input" => 0.50,
        "Output" => 0.32,
        "Reasoning" => 0.20,
        _ => BY_PLACE[index.min(BY_PLACE.len() - 1)],
    }
}
