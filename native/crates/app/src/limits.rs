//! The provider's limits: their rows in the details card ("Usage limits" of the web app) and the
//! notice above the message field while a session is nearly spent.

use rune::{Color, El, col, el, icon, row, text};
use talia_native_client::limits::{self, Card, Group, Low, Tile, Tone};
use talia_native_client::time::Millis;

use crate::app::usage::Metric;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};

/// The rows of the card, or none before the server has said what its providers are.
pub fn section(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let card = main.limits_card(now)?;
    let section = col()
        .key("limits")
        .role("group")
        .label("Usage limits")
        .px(2.0)
        .gap(6.0);
    Some(match card {
        Card::Status { value, notice } => section.child(status(look, value, &notice)),
        Card::Tiles { groups, hidden } => {
            let open = main.settings.limits_open;
            let more = (hidden > 0).then(|| fold(look, open, hidden));
            section
                .children(
                    groups
                        .iter()
                        .enumerate()
                        .map(|(index, one)| group(look, one, index == 0)),
                )
                .children(more)
        }
    })
}

/// The usage page with the limits shown, as a press on a row of the card opens it.
fn open_limits(app: &mut App) {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.open_usage(now);
        main.show_usage_metric(Metric::Limits, now);
    }
}

fn status(look: &Look, value: &str, notice: &str) -> El {
    row()
        .key("limits-status")
        .h(28.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .label(format!("Limits: {value}. {notice}"))
        .help(format!("{notice}\nOpen usage"))
        .hover_fill(look.hover)
        .radius(7.0)
        .role("link")
        .focusable(true)
        .on_press(open_limits)
        .child(icon(&icons::TIMER, 16.0).color(look.muted))
        .child(
            text("Limits")
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0),
        )
        .child(text(value).font(SMALL_MEDIUM).color(look.muted))
}

fn group(look: &Look, group: &Group, first: bool) -> El {
    let sign = if group.driver == "claudeAgent" {
        icon(&icons::CLAUDE, 14.0).color(look.muted)
    } else {
        icon(&icons::AGENT, 14.0).color(look.muted)
    };
    let heading = row()
        .h(24.0)
        .pl(10.0)
        .pr(4.0)
        .gap(10.0)
        .items_center()
        .child(sign)
        .child(
            text(group.label.as_str())
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .truncate(),
        )
        .children(first.then(|| text("Left").font(TINY).color(look.muted)));
    // Two short windows share a line; a long name, or one window alone, has a line of its own.
    let alone = group.tiles.len() == 1;
    let mut lines: Vec<Vec<&Tile>> = Vec::new();
    for one in &group.tiles {
        let wide = |tile: &Tile| tile.wide || alone;
        match lines.last_mut() {
            Some(line) if !wide(one) && line.len() == 1 && !wide(line[0]) => line.push(one),
            _ => lines.push(vec![one]),
        }
    }
    col()
        .gap(2.0)
        .child(heading)
        .children(lines.into_iter().map(|line| {
            let full = line.len() == 1 && (line[0].wide || alone);
            let half = line.len() == 1 && !full;
            row()
                .pl(4.0)
                .gap(14.0)
                .children(
                    line.into_iter()
                        .map(|one| tile(look, one).grow(1.0).flex_basis(0.0)),
                )
                .children(half.then(|| el().grow(1.0).flex_basis(0.0)))
        }))
}

/// The colour of a share that runs short.
fn ink(look: &Look, tone: Tone) -> Color {
    match tone {
        Tone::Plain => look.title,
        Tone::Warning => look.waiting,
        Tone::Error => look.failed,
    }
}

fn tile(look: &Look, tile: &Tile) -> El {
    let ink = ink(look, tile.tone);
    row()
        .key(format!("limit-{}", tile.key))
        .h(28.0)
        .px(6.0)
        .gap(4.0)
        .min_w(0.0)
        .items_center()
        .radius(7.0)
        .label(tile.spoken.clone())
        .help(format!("{}\nOpen usage", tile.detail.join("\n")))
        .hover_fill(look.hover)
        .role("link")
        .focusable(true)
        .on_press(open_limits)
        .child(
            text(tile.label.as_str())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0)
                .truncate(),
        )
        .children(
            tile.runs_out
                .then(|| icon(&icons::TRENDING, 12.0).color(ink)),
        )
        .child(
            text(format!("{}%", limits::share_shown(tile.left)))
                .font(SMALL_MEDIUM)
                .color(ink),
        )
}

fn fold(look: &Look, open: bool, hidden: usize) -> El {
    let words = if open {
        "Show fewer".to_owned()
    } else {
        format!("Show {hidden} more")
    };
    row().pl(4.0).child(
        text(words)
            .key("limits-more")
            .role("button")
            .focusable(true)
            .expanded(open)
            .font(TINY_MEDIUM)
            .color(look.muted)
            .px(6.0)
            .py(4.0)
            .radius(6.0)
            .hover_fill(look.hover)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.settings.limits_open = !main.settings.limits_open;
                }
            }),
    )
}

/// "Claude usage low", above the message field, with a way over to another provider.
pub fn notice(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let low: Low = main.low_limit(now)?;
    let provider = limits::driver_name(&low.driver).to_owned();
    let share = format!("{}% left", limits::left(&low.window));
    let detail = [
        Some(format!("{} window", low.window.label)),
        limits::resets_in(&low.window, now),
        limits::runs_out_in(&low.window, now),
    ];
    let detail: Vec<String> = detail.into_iter().flatten().collect();
    let other = main.switch_target().map(|account| {
        let name = if account.name.is_empty() {
            limits::driver_name(&account.driver).to_owned()
        } else {
            account.name.clone()
        };
        let instance = account.instance.clone();
        text(format!("Switch to {name}"))
            .key("low-switch")
            .role("button")
            .focusable(true)
            .font(TINY_MEDIUM)
            .color(look.muted)
            .px(8.0)
            .py(4.0)
            .radius(6.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.switch_provider(&instance);
                }
            })
    });
    let resets = low.window.resets_at;
    let key = low.key.clone();
    let dismiss = el()
        .key("low-dismiss")
        .role("button")
        .focusable(true)
        .label("Dismiss low usage notice")
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.dismiss_low(&key, resets);
            }
        });
    Some(
        row()
            .key("low-limit")
            .role("status")
            .label(format!("{provider} usage low, {share}"))
            .px(14.0)
            .py(8.0)
            .gap(8.0)
            .items_center()
            .child(icon(&icons::GAUGE, 14.0).color(look.waiting))
            .child(
                text(format!("{provider} usage low"))
                    .font(TINY_MEDIUM)
                    .color(look.title)
                    .truncate(),
            )
            .child(
                text(share)
                    .font(TINY_MEDIUM)
                    .color(look.waiting)
                    .px(8.0)
                    .py(2.0)
                    .radius(6.0)
                    .fill(look.waiting.alpha(0.12))
                    .help(detail.join("\n")),
            )
            .child(el().grow(1.0))
            .children(other)
            .child(dismiss),
    )
}
