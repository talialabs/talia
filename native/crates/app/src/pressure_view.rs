//! The sign at the foot of the sidebar that a machine is short of something, and its list: what
//! that means, the heaviest agents, and "Dismiss notice" (`SidebarHostPressureWarning.tsx`).

use rune::{Align, El, ScrollSpec, Side, Tx, col, el, icon, row, text};
use talia_native_client::pressure::{self, Agent, Hide, KINDS, Kind, Strained};

use crate::app::{App, Main};
use crate::environments;
use crate::icons;
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::pages_view;
use crate::release_view::foot_button;

/// The key of the sign.
const SIGN: &str = "host-pressure";
/// And of its list.
const LIST: &str = "pressure-list";

/// What goes at the right end of the sidebar's foot: that a server is not reached, the warning, and
/// after them what `release` has there, so that the arrow of an update always stands in the corner.
pub fn foot(app: &App, main: &Main, look: &Look, mut release: Vec<El>) -> Vec<El> {
    let signs: Vec<El> = { environments::lost(app, look).into_iter() }
        .chain(sign(app, main, look))
        .collect();
    if signs.is_empty() {
        return release;
    }
    // What `release` ends with stands last. One gap pushes both to the end; it brings its own.
    let last = release.len().saturating_sub(1);
    if release.is_empty() && !pages_view::covered(main) {
        release.push(el().key("pressure-gap").grow(1.0));
        release.extend(signs);
    } else {
        release.splice(last..last, signs);
    }
    release
}

fn sign(app: &App, main: &Main, look: &Look) -> Option<El> {
    let words = pressure::sign_words(&app.strained(main))?;
    let sign = foot_button(look, SIGN)
        .label(words.clone())
        .help(words)
        .expanded(app.pressure.open)
        .child(icon(&icons::WARNING, 16.0).color(look.waiting))
        .press_on_return()
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.pressure.open = !app.pressure.open;
            // The keyboard goes into the list, where Tab reaches its lines and Escape closes it.
            if app.pressure.open {
                tx.focus(LIST, false);
            }
        });
    Some(sign)
}

fn close(app: &mut App) {
    app.pressure.open = false;
}

/// The list of the sign, over the window.
pub fn overlays(app: &App, main: &Main, dark: bool) -> Vec<El> {
    if !app.pressure.open || main.sidebar_hidden {
        return Vec::new();
    }
    let shown = app.strained(main);
    if shown.is_empty() {
        return Vec::new();
    }
    let look = app.look(dark);
    let scrim = crate::floats::scrim("pressure-scrim", SIGN.to_owned(), close);
    let mut list = col()
        .key(LIST)
        .focusable(true)
        // Not a `surface`: it has the keyboard itself, and Space would press it and not page.
        .hit()
        .role("dialog")
        .label(pressure::sign_words(&shown).unwrap_or_default())
        .anchored(SIGN.to_owned(), Side::Top, Align::End, 4.0)
        .w(296.0)
        .max_h(420.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(12.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .on_escape(|app: &mut App, tx: &mut Tx| {
            close(app);
            tx.focus(SIGN, true);
        })
        .closes_when_left(close);
    if let [one] = &shown[..] {
        list = list
            .children(explanations(look, &one.kinds, Some(one)))
            .children(agents(app, main, look, one));
    } else {
        let kinds: Vec<Kind> = (KINDS.into_iter())
            .filter(|kind| shown.iter().any(|one| one.kinds.contains(kind)))
            .collect();
        list = list.children(explanations(look, &kinds, None));
        for one in &shown {
            list = list.child(machine(app, main, look, one, kinds.len() > 1));
        }
    }
    vec![scrim, list.child(dismiss(look, &shown))]
}

/// Each kind's title and what it means; with one machine's name and reading where it is one.
fn explanations(look: &Look, kinds: &[Kind], one: Option<&Strained>) -> Vec<El> {
    let each = kinds.iter().enumerate().map(|(at, &kind)| {
        let title = pressure::title(kind, one.map(|one| one.label.as_str()));
        let means = pressure::explanation(kind, one.map(|one| &one.pressure));
        col()
            .key(format!("pressure-kind:{}", pressure::title(kind, None)))
            .pt(if at == 0 { 0.0 } else { 12.0 })
            .gap(4.0)
            .child(
                text(title)
                    .role("heading")
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .wrap_anywhere(),
            )
            .child(text(means).font(TINY).color(look.muted).wrap())
    });
    each.collect()
}

/// One of several machines: its name, its own problems, and its agents.
fn machine(app: &App, main: &Main, look: &Look, one: &Strained, several: bool) -> El {
    let titles = several.then(|| {
        let titles = one.kinds.iter().map(|&kind| pressure::title(kind, None));
        let line = titles.collect::<Vec<_>>().join(" · ");
        col()
            .pt(2.0)
            .child(text(line).font(TINY).color(look.muted).wrap())
    });
    let macos = pressure::macos_words(&one.pressure)
        .filter(|_| one.kinds.contains(&Kind::Memory))
        .map(|words| {
            col()
                .pt(4.0)
                .child(text(words).font(TINY).color(look.muted).wrap())
        });
    col()
        .key(format!("pressure-machine:{}", one.environment))
        .pt(12.0)
        .child(el().h(1.0).w_full().fill(look.line))
        .child(
            col().pt(8.0).child(
                text(one.label.clone())
                    .font(SMALL)
                    .color(look.text)
                    .truncate(),
            ),
        )
        .children(titles)
        .children(macos)
        .children(agents(app, main, look, one))
}

/// A word that is pressed, at the end of an agent's line.
fn word(look: &Look, key: String, words: &str, label: String) -> El {
    row()
        .key(key)
        .h(20.0)
        .px(4.0)
        .radius(5.0)
        .items_center()
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(label)
        .hover_fill(look.hover)
        .child(text(words.to_owned()).font(TINY).color(look.muted))
}

/// The machine's heaviest agents, each with its thread's name.
fn agents(app: &App, main: &Main, look: &Look, one: &Strained) -> Option<El> {
    let agents = pressure::agents(&one.pressure);
    if agents.is_empty() {
        return None;
    }
    let server = &one.environment;
    let screen = (app.every_screen(main))
        .find(|(id, _)| id == server)
        .map(|(_, screen)| screen)?;
    let lines = agents
        .into_iter()
        .enumerate()
        .map(|(at, agent)| line(look, server, screen, at, agent));
    let list = col().key(format!("pressure-agents:{server}"));
    Some(list.pt(8.0).gap(4.0).children(lines))
}

fn line(look: &Look, server: &str, screen: &Main, at: usize, agent: Agent) -> El {
    let Agent {
        thread,
        agent,
        usage,
    } = agent;
    let row_of = thread
        .as_deref()
        .and_then(|id| screen.view.shell.thread(id));
    let name = match (row_of, &thread) {
        (Some(row), _) => row.title.clone(),
        (None, None) => format!("{agent} (shared)"),
        (None, Some(_)) => agent,
    };
    let key = format!(
        "pressure-agent:{server}:{}",
        thread.clone().unwrap_or_else(|| at.to_string())
    );
    let title = text(name.clone()).font(SMALL).color(look.text).truncate();
    let mut title_of = col().key(key.clone()).grow(1.0).min_w(0.0);
    if let Some(thread) = thread.clone() {
        let server = server.to_owned();
        title_of = title_of
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(name.clone())
            .radius(5.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                close(app);
                app.open_there(&server, tx, |main| {
                    main.open_thread(&thread);
                });
            });
    }
    let movable = row_of.is_some_and(|row| screen.can_move_now(row));
    let moves = thread.clone().filter(|_| movable).map(|thread| {
        let server = server.to_owned();
        word(look, format!("{key}:move"), "Move", format!("Move {name}")).on_press(
            move |app: &mut App| {
                close(app);
                crate::handoff_view::ask(app, &server, &thread);
            },
        )
    });
    let stops = thread.filter(|_| screen.can_force_stop()).map(|thread| {
        let server = server.to_owned();
        let going = screen.forcing_agent(&thread);
        let words = if going {
            "Force stopping..."
        } else {
            "Force stop"
        };
        word(
            look,
            format!("{key}:stop"),
            words,
            format!("{words} {name}"),
        )
        .disabled(going)
        .on_press(move |app: &mut App| {
            if let Some(screen) = app.server_mut(&server) {
                screen.force_stop_agent(&thread);
            }
        })
    });
    row()
        .key(format!("{key}:line"))
        .gap(8.0)
        .items_center()
        .child(title_of.child(title))
        .child(text(usage).font(TINY).color(look.muted))
        .children(moves)
        .children(stops)
}

fn dismiss(look: &Look, shown: &[Strained]) -> El {
    let entry = |key: &'static str, sign, words: &'static str, how: Hide| {
        row()
            .key(key)
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .radius(7.0)
            .items_center()
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(words)
            .hover_fill(look.hover)
            .child(icon(sign, 14.0).color(look.muted))
            .child(text(words).font(SMALL).color(look.text))
            .on_press(move |app: &mut App| app.hide_pressure(how))
    };
    let readings = shown.iter().map(|one| &one.pressure);
    let until_clear = pressure::can_hide_until_clear(readings).then(|| {
        entry(
            "pressure-until-clear",
            &icons::CIRCLE_CHECK,
            "Until it clears",
            Hide::UntilClear,
        )
    });
    col()
        .key("pressure-dismiss")
        .pt(12.0)
        .child(el().h(1.0).w_full().fill(look.line))
        .child(
            col()
                .pt(8.0)
                .pb(4.0)
                .child(text("Dismiss notice").font(TINY).color(look.muted)),
        )
        .children(until_clear)
        .child(entry(
            "pressure-hour",
            &icons::CLOCK,
            "For 1 hour",
            Hide::Hour,
        ))
        .child(entry(
            "pressure-tomorrow",
            &icons::CALENDAR_CLOCK,
            "Until tomorrow",
            Hide::Tomorrow,
        ))
}
