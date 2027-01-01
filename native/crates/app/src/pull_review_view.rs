//! A row's quick actions (`PullRequestSpeedActions`) and the menu of forges beside the search.

use rune::{Drag, El, Icon, Phase, Tx, col, el, row, text};
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_review;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use crate::app::pulls::Dropdown;
use crate::app::{App, Main};
use crate::icons;
use crate::issues_view::entry;
use crate::list_row_view::{step, tall};
use crate::look::{Look, SMALL};
use crate::pulls_view::{dropdown, dropper};

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn words(action: &str) -> (&'static str, &'static str, &'static Icon) {
    match action {
        "close" => ("Close", "Close", &icons::CLOSE),
        "merge" => ("Merge", "Merge", &icons::MERGE),
        "ready" => ("Ready for review", "Ready for review", &icons::PULL_REQUEST),
        _ => ("Reopen", "Reopen", &icons::PULL_REQUEST),
    }
}

/// In a narrower row the buttons are signs only, or nothing is left of the title beside them.
pub(crate) const NAMED: f32 = 440.0;

/// The buttons at a row's end while Shift is held, or while one of them runs.
pub(crate) fn quick(look: &Look, main: &Main, one: &Entry, across: f32) -> Option<El> {
    let key = one.key();
    let running = main.pull_review.running(&key);
    // A drag's rows keep their buttons, also when Shift is let go under it.
    let swept = main.pull_swept(&key);
    if !main.pull_review.speed() && running.is_none() && !swept {
        return None;
    }
    let offered = main.pull_review.offered(one);
    if offered.is_empty() || !main.pull_may_write() {
        return None;
    }
    let buttons = offered.into_iter().map(|action| {
        let (label, numbered, sign) = words(action);
        let entry = one.clone();
        let busy = running == Some(action);
        let variant = if action == "close" {
            Variant::DestructiveOutline
        } else {
            Variant::Outline
        };
        let held = running.is_some() && !busy;
        let button = if across < NAMED {
            IconButton::new(sign, label)
                .size(Square::Xs)
                .variant(variant)
                .icon_size(12.0)
                .help(label)
                .loading(busy)
                .unavailable(held)
                .build(look.paint())
        } else {
            Button::new(label)
                .size(Size::Xs)
                .variant(variant)
                .icon(sign)
                .icon_size(12.0)
                .loading(busy)
                .unavailable(held)
                .build(look.paint())
        };
        let button = button
            .key(format!("pull-quick:{action}:{key}"))
            .label(format!("{numbered} #{}", one.number));
        if running.is_some() {
            return button;
        }
        if action == "close" {
            return sweeps_from(look, button, swept, entry, across);
        }
        button.on_press(move |app: &mut App| {
            let now = app.time();
            act(app, |main| main.quick_pull(&entry, action, now));
        })
    });
    Some(
        row()
            .key(format!("pull-quick:{key}"))
            .role("group")
            .label(format!("Quick actions for pull request #{}", one.number))
            .gap(4.0)
            .items_center()
            .self_center()
            .children(buttons),
    )
}

/// How far the pointer goes before a press on "Close" is a drag (the web app's).
const DRAG: f32 = 6.0;
/// Further right than this the pointer has left the list.
const OUTSIDE: f32 = 80.0;
/// The buttons stand at a row's right end, no further from it than this: a pointer that went
/// further left than the rest of the row is taken to have left the list.
pub(crate) const BUTTONS: f32 = 200.0;
const BUTTON: f32 = 24.0;

/// "Close", which also closes every row it is dragged over.
fn sweeps_from(look: &Look, button: El, swept: bool, entry: Entry, across: f32) -> El {
    let height = step(tall(across));
    // From a row's top to the top of its buttons.
    let above = (tall(across) - BUTTON) / 2.0;
    let leftmost = (across - BUTTONS).max(BUTTONS);
    let button = if swept {
        button.border(1.0, look.failed).a11y_selected(true)
    } else {
        button
    };
    let pressed = entry.clone();
    button
        .on_press(move |app: &mut App| {
            let now = app.time();
            act(app, |main| main.quick_pull(&pressed, "close", now));
        })
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            let now = app.time();
            let key = entry.key();
            let Some(main) = app.main_mut() else { return };
            match drag.phase {
                // Nothing is left of a drag whose release never came.
                Phase::Down => main.drop_pull_sweep(),
                Phase::Move => {
                    // Once it is a drag it stays one, also back over its own button.
                    if drag.dx.hypot(drag.dy) > DRAG {
                        drag.data = 1.0;
                    }
                    if drag.data > 0.0 {
                        // From the button where it now is: right also after the list scrolled.
                        let below = ((above + drag.y) / height).floor() as i64;
                        let inside = drag.dx < OUTSIDE && drag.dx > -leftmost;
                        main.sweep_pulls(&key, inside.then_some(below));
                    }
                }
                Phase::Up => {
                    if drag.data > 0.0 {
                        main.end_pull_sweep(&key, !drag.cancelled(), now);
                    }
                }
            }
        })
}

fn chosen_label(main: &Main) -> Option<String> {
    let host = main.pulls.filter().host.as_deref()?;
    let hosts = main.pull_review.hosts();
    let found = hosts.iter().find(|one| one.host.eq_ignore_ascii_case(host));
    Some(found.map_or_else(
        || host.to_owned(),
        |one| pull_review::host_label(hosts, &one.host, &one.kind),
    ))
}

/// "All", or the forge the list is narrowed to. `arrow`: with the sign that it opens a list.
pub(crate) fn host_button(look: &Look, main: &Main, arrow: bool) -> El {
    let chosen = chosen_label(main);
    let words = chosen.clone().unwrap_or_else(|| "All".to_owned());
    let label = format!(
        "Filter by provider: {}",
        chosen.unwrap_or_else(|| "All forges".to_owned())
    );
    let long = words.chars().count() > "GitHub".len();
    let button = Button::new(words)
        .size(Size::Lg)
        .variant(Variant::Outline)
        .icon(&icons::PLUG)
        .icon_size(14.0);
    let button = if arrow {
        button.trailing(&icons::CHEVRON_DOWN)
    } else {
        button
    };
    let button = button
        .build(look.paint())
        .key("pull-host")
        // As "Sort", "Filters" and "Views" beside it.
        .fill(look.raised)
        .label(label);
    // "All", "GitHub" and "GitLab" are whole, and the name of the view beside them gives way. A longer
    // one is cut too, but keeps as much room as those.
    let button = if long {
        let whole = if arrow { 106.0 } else { 86.0 };
        button.max_w(220.0).min_w(whole).shrink()
    } else {
        button
    };
    dropper(button, Dropdown::Host, "pull-host", main)
}

/// The forges, and one that could not be read with why.
pub(crate) fn hosts(look: &Look, main: &Main) -> [El; 2] {
    let chosen = main.pulls.filter().host.clone();
    let hosts = main.pull_review.hosts();
    let mut rows = vec![
        entry(
            look,
            "pull-host:all".to_owned(),
            "All forges",
            Some(chosen.is_none()),
        )
        .on_press(|app: &mut App| act(app, |main| main.set_pull_host(None))),
    ];
    for one in hosts {
        let on = chosen
            .as_deref()
            .is_some_and(|chosen| chosen.eq_ignore_ascii_case(&one.host));
        let name = pull_review::host_label(hosts, &one.host, &one.kind);
        let key = format!("pull-host:{}", one.host);
        let line = entry(look, key, &name, Some(on));
        if one.configured {
            let host = one.host.clone();
            rows.push(line.on_press(move |app: &mut App| {
                act(app, |main| main.set_pull_host(Some(host.clone())));
            }));
        } else {
            let why = one.detail.as_deref();
            let why = why.unwrap_or("This host could not be read.");
            rows.push(
                col()
                    .key(format!("pull-host-off:{}", one.host))
                    .child(line.aria_disabled(true))
                    .child(
                        el().px(30.0)
                            .pb(4.0)
                            .child(text(why.to_owned()).font(SMALL).color(look.muted).wrap()),
                    ),
            );
        }
    }
    dropdown(look, main, "pull-host", "Filter by provider", rows)
}
