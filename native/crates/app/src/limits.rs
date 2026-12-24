//! The provider's limits: their rows in the details card ("Usage limits" of the web app) and the
//! notice above the message field while a session is nearly spent.

use rune::{Color, El, Icon, col, el, icon, row, text};
use talia_native_client::limits::{self, Group, Low, Row, Tone};
use talia_native_client::time::Millis;

use crate::app::settings::Page;
use crate::app::usage::Metric;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY_MEDIUM};

/// The session and week rows of the card, or none where the server never reported limits.
pub fn section(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let details = main.limits_details(now)?;
    let mut rows = Vec::new();
    if details.needs_access {
        rows.push(access(look, main));
    }
    rows.extend(details.unavailable.as_deref().map(|why| status(look, why)));
    for (index, group) in details.groups.iter().enumerate() {
        let windows = group.rows.iter().map(|one| window(look, group, one, now));
        if group.plain {
            rows.extend(windows);
            continue;
        }
        let at_first = group.shut.weekly.is_none();
        let open = main.limits_open(&group.key, at_first);
        rows.push(fold(look, details.one_provider, group, index, open));
        if open {
            rows.extend(windows);
        }
    }
    (!rows.is_empty()).then(|| {
        col()
            .key("limits")
            .role("group")
            .label("Usage limits")
            .children(rows)
    })
}

/// A row of the card with its icon.
fn line(look: &Look, sign: &'static Icon) -> El {
    row()
        .h(28.0)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .child(icon(sign, 16.0).color(look.muted))
}

fn kind_sign(weekly: bool) -> &'static Icon {
    if weekly {
        &icons::CALENDAR
    } else {
        &icons::CLOCK
    }
}

fn used_word() -> &'static str {
    if limits::shows_used() { "used" } else { "left" }
}

/// One window: its name, and how much of it is left.
fn window(look: &Look, group: &Group, one: &Row, now: Millis) -> El {
    let at = |then| limits::clock_time(then, now);
    let mut help = vec![one.title.clone(), group.label.clone()];
    help.extend(one.account.clone());
    help.extend(one.timing(at));
    help.extend(one.runs_out.clone());
    help.push("Open usage".to_owned());
    let name = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(
            text(one.label.as_str())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
        .children(
            one.who
                .as_deref()
                .map(|who| text(who).font(SMALL).color(look.muted).truncate()),
        );
    let share = row()
        .gap(4.0)
        .items_center()
        .children(
            one.ahead
                .then(|| icon(&icons::TRENDING, 12.0).color(look.waiting)),
        )
        .child(
            text(format!("{}%", limits::share_shown(one.left)))
                .font(SMALL_MEDIUM)
                .color(ink(look, one.tone)),
        )
        .child(text(used_word()).font(SMALL).color(look.muted));
    line(look, kind_sign(one.weekly))
        .key(format!("limit-{}", one.key))
        .label(one.spoken(at))
        .help(help.join("\n"))
        .hover_fill(look.hover)
        .role("link")
        .focusable(true)
        .on_press(open_limits)
        .child(name)
        .child(share)
}

/// The row that shows and hides the windows of a group, and says the nearest while they are hidden.
fn fold(look: &Look, one_provider: bool, group: &Group, index: usize, open: bool) -> El {
    let weekly = group.shut.weekly.as_deref();
    let shut_week = weekly.filter(|_| !open);
    let name = if one_provider {
        shut_week.unwrap_or("Usage limits")
    } else {
        &group.label
    };
    let pooled = (open && group.accounts > 1).then(|| format!("{} accounts", group.accounts));
    let muted = [
        shut_week.filter(|_| !one_provider).map(str::to_owned),
        group.account.clone().or(pooled),
    ];
    let muted: Vec<String> = muted.into_iter().flatten().collect();
    let mut spoken = vec![name.to_owned()];
    spoken.extend(muted.clone());
    let title = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(text(name).font(SMALL_MEDIUM).color(look.title).truncate())
        .children(
            muted
                .into_iter()
                .map(|words| text(words).font(SMALL).color(look.muted).truncate()),
        );
    let shares = (!open).then(|| {
        let mut shown = Vec::new();
        for (label, left, tone) in &group.shut.shares {
            let share = format!("{}%", limits::share_shown(*left));
            // Without a week the name of each window is read out before its share.
            spoken.push(match weekly {
                Some(_) => share.clone(),
                None => format!("{label} {share}"),
            });
            shown.push(text(share).font(SMALL_MEDIUM).color(ink(look, *tone)));
        }
        // The word is drawn once, so it is read once, behind the last share.
        if let Some(last) = spoken.last_mut() {
            *last = format!("{last} {}", used_word());
        }
        if weekly.is_some() {
            shown.push(text(used_word()).font(SMALL).color(look.muted));
        }
        if group.shut.more > 0 {
            let more = format!("+{}", group.shut.more);
            spoken.push(more.clone());
            shown.push(text(more).font(SMALL).color(look.muted));
        }
        let gap = if weekly.is_some() { 4.0 } else { 12.0 };
        row().gap(gap).items_center().children(shown)
    });
    let chevron = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let key = group.key.clone();
    let at_first = weekly.is_none();
    line(look, kind_sign(weekly.is_some()))
        .key(format!("limits-fold-{index}"))
        .label(spoken.join(", "))
        .hover_fill(look.hover)
        .role("button")
        .focusable(true)
        .expanded(open)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_limits(&key, at_first);
            }
        })
        .child(title)
        .children(shares)
        .child(icon(chevron, 16.0).color(look.muted))
}

/// The row that stands for limits the server may not read yet. It opens the usage page; who may
/// allow the reading has a button for it too, which asks there, or, where the login was answered
/// "Don't allow", goes to the switch on its card in the settings.
fn access(look: &Look, main: &Main) -> El {
    let may = main.may_manage_providers();
    let asks = main.may_set_up_usage();
    let name = line(look, &icons::CLOCK)
        .key("limits-access")
        .role("link")
        .focusable(true)
        .label(if may { "Limits" } else { "Limits: Unavailable" })
        .help("Allow usage access to show this agent's limits.\nOpen usage")
        .grow(1.0)
        .hover_fill(look.hover)
        .on_press(open_limits)
        .child(
            text("Limits")
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0),
        )
        .children((!may).then(|| text("Unavailable").font(SMALL_MEDIUM).color(look.muted)));
    let set_up = may.then(|| {
        row()
            .key("limits-set-up")
            .role("button")
            .focusable(true)
            .label("Set up usage access")
            .h(22.0)
            .px(8.0)
            .mr(10.0)
            .center()
            .radius(6.0)
            .border(1.0, look.line)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if asks {
                    open_limits(app);
                } else if let Some(main) = app.main_mut()
                    && let Some(instance) = main.usage_account().map(|(one, _)| one.to_owned())
                {
                    main.open_settings(Page::Providers);
                    main.show_provider(&instance);
                }
            })
            .child(text("Set up").font(TINY_MEDIUM).color(look.title))
    });
    row().items_center().child(name).children(set_up)
}

/// The usage page with the limits shown, as a press on a row of the card opens it.
pub(crate) fn open_limits(app: &mut App) {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.open_usage(now);
        main.show_usage_metric(Metric::Limits, now);
    }
}

fn status(look: &Look, notice: &str) -> El {
    line(look, &icons::CLOCK)
        .key("limits-status")
        .label(format!("Limits: Unavailable. {notice}"))
        .help(format!("{notice}\nOpen usage"))
        .hover_fill(look.hover)
        .role("link")
        .focusable(true)
        .on_press(open_limits)
        .child(
            text("Limits")
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0),
        )
        .child(text("Unavailable").font(SMALL_MEDIUM).color(look.muted))
}

/// The colour of a share that runs short.
fn ink(look: &Look, tone: Tone) -> Color {
    match tone {
        Tone::Plain => look.title,
        Tone::Warning => look.waiting,
        Tone::Error => look.failed,
    }
}

/// The share in the low-usage notice, which opens the limits of every account.
pub(crate) const SHARE: &str = "low-share";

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
    let badge = row()
        .px(8.0)
        .py(2.0)
        .radius(6.0)
        .fill(look.waiting.alpha(0.12))
        .help(detail.join("\n"))
        .child(text(share.as_str()).font(TINY_MEDIUM).color(look.waiting));
    // A press on the share shows the limits of every account.
    let badge = if main.limits_report(now).is_some() {
        badge
            .key(crate::pane_view::way_back(main, SHARE))
            .role("button")
            .focusable(true)
            .label(format!("{share}, show usage limits"))
            .expanded(main.low_open())
            .hover_fill(look.waiting.alpha(0.2))
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_low();
                }
            })
    } else {
        badge
    };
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
                    .color(look.waiting)
                    .truncate(),
            )
            .child(badge)
            .child(el().grow(1.0))
            .children(other)
            .child(dismiss),
    )
}
