//! The Limits tab of the usage page (`UsageLimitsPooled`): for each provider a card per window,
//! with what is left of it over all logins and a bar per login.

use crate::app::notices::Notice;
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Tx, col, el, hex, icon, row, text};
use talia_native_client::connection::State as Connection;
use talia_native_client::limits::{self, Pace};
use talia_native_client::time::Millis;
use talia_native_client::usage::{self, Provider, pools};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::usage_chart::color;
use crate::{agent_sign, icons};

const PERCENT: TextStyle = TextStyle::new(28.0, 600.0);
/// The column beside the bars.
const SIDE: f32 = 176.0;
const BAR: f32 = 32.0;

fn provider(driver: &str) -> Option<Provider> {
    Provider::ALL.into_iter().find(|one| one.driver() == driver)
}

fn mark(look: &Look, driver: &str) -> El {
    let sign = agent_sign::logo(look, driver, 16.0);
    if driver == "claudeAgent" {
        sign.color(hex("#d97757").unwrap_or(look.claude))
    } else {
        sign
    }
}

fn card(look: &Look) -> El {
    col()
        .padding(16.0)
        .gap(12.0)
        .radius(10.0)
        .border(1.0, look.line)
        .fill(look.card)
}

/// What went wrong with a provider or a source, over the list or under it.
fn notices(look: &Look, notices: &[String]) -> Option<El> {
    if notices.is_empty() {
        return None;
    }
    let lines = notices.iter().map(|notice| {
        row()
            .gap(8.0)
            .items_start()
            .child(icon(&icons::WARNING, 14.0).color(look.muted))
            .child(
                text(notice.as_str())
                    .font(SMALL)
                    .color(look.text)
                    .wrap()
                    .grow(1.0),
            )
    });
    let said = notices.join(". ");
    Some(
        card(look)
            .key("usage-limit-notices")
            .role("alert")
            .label(said)
            .gap(6.0)
            .children(lines),
    )
}

fn pace_icon(look: &Look, pace: Pace) -> El {
    let (sign, words): (&'static Icon, &str) = match pace {
        Pace::Ahead => (
            &icons::TRENDING_UP,
            "Ahead of pace: spending faster than the window elapses",
        ),
        Pace::On => (&icons::GAUGE, "On pace with the window"),
        Pace::Under => (
            &icons::TRENDING_DOWN,
            "Under pace: headroom left for the rest of the window",
        ),
    };
    el().role("img")
        .label(words)
        .help(words)
        .child(icon(sign, 14.0).color(look.muted))
}

/// What the pointer over a login's bar says (`SegmentPopover`).
fn detail(one: &pools::Segment, now: Millis) -> String {
    let mut lines =
        vec![{ one.name.clone() }.unwrap_or_else(|| limits::driver_name(&one.driver).to_owned())];
    if let Some(plan) = &one.plan {
        lines.push(format!("Plan: {plan}"));
    }
    if !one.place.is_empty() {
        let how = if one.signed_in { "Signed in" } else { "Via" };
        lines.push(format!("{how}: {}", one.place));
    }
    let word = if limits::shows_used() { "Used" } else { "Left" };
    lines.push(format!("{word}: {}%", limits::share_shown(one.remaining)));
    if let Some(at) = one.resets_at {
        let when = usage::date_time_local(at);
        let in_time = (at > now).then(|| format!("in {}, ", limits::duration(at - now)));
        lines.push(format!("Resets: {}{when}", in_time.unwrap_or_default()));
    }
    if let Some(left) = one.time_left {
        lines.push(format!("Even pace: {} by now", limits::share_words(left)));
    }
    if one.restores > 0 {
        lines.push(format!("Restores: +{}% of pool", one.restores));
    }
    lines.join("\n")
}

/// A layer over the whole of a bar.
fn layer() -> El {
    row().absolute(0.0, 0.0).w_full().h_full()
}

/// A share of a layer's width.
#[expect(clippy::cast_possible_truncation, reason = "a share of a width")]
fn share(of_hundred: f64) -> El {
    el().w(0.0).grow(of_hundred.max(0.0) as f32).h_full()
}

struct Bar {
    key: String,
    ink: Color,
    /// More than one login stands side by side: each says which it is and what it has.
    named: bool,
    now: Millis,
}

fn segment(look: &Look, bar: &Bar, one: &pools::Segment) -> El {
    let ink = one.accent.as_deref().and_then(hex).unwrap_or(bar.ink);
    let left = f64::from(one.remaining);
    // What the reset brings back, in a lighter shade over what is spent.
    let back = if one.restores > 0 {
        one.refills.min(100.0 - left)
    } else {
        0.0
    };
    // Consumed: the bar fills, and what the reset gives back is a darker stretch at its end.
    let fill = if limits::shows_used() {
        let used = 100.0 - left;
        layer()
            .child(share(used - back).fill(ink.alpha(0.35)))
            .child(share(back).fill(ink.alpha(0.55)))
            .child(share(left))
    } else {
        layer()
            .child(share(left).fill(ink.alpha(0.35)))
            .child(share(100.0 - left - back))
            .child(share(back).fill(ink.alpha(0.14)))
    };
    let tick = one.time_left.map(|time| {
        let time = limits::share_shown(time);
        layer()
            .items_center()
            .child(share(f64::from(time.clamp(2, 98))))
            .child(el().w(2.0).h(BAR - 4.0).radius(1.0).fill(look.title))
            .child(share(100.0 - f64::from(time.clamp(2, 98))))
    });
    let who = if bar.named {
        one.who()
    } else {
        limits::driver_name(&one.driver).to_owned()
    };
    let chip = (one.refill.is_some() || one.credits > 0).then(|| {
        row()
            .px(6.0)
            .h(18.0)
            .radius(4.0)
            .gap(6.0)
            .items_center()
            .fill(look.raised.alpha(0.85))
            .children(
                { one.refill.as_deref() }.map(|words| text(words).font(TINY).color(look.text)),
            )
            .children((one.credits > 0).then(|| {
                row()
                    .gap(2.0)
                    .items_center()
                    .child(icon(&icons::TICKET, 12.0).color(look.text))
                    .child(
                        text(one.credits.to_string())
                            .font(TINY_MEDIUM)
                            .color(look.text),
                    )
            }))
    });
    let words = layer()
        .px(8.0)
        .gap(6.0)
        .items_center()
        .child(text(who).font(TINY_MEDIUM).color(look.text).truncate())
        .children(bar.named.then(|| {
            text(format!("{}%", limits::share_shown(one.remaining)))
                .font(TINY_MEDIUM)
                .color(look.title)
        }))
        .child(el().grow(1.0))
        .children(chip);
    el().key(bar.key.as_str())
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h(BAR)
        .clip_rounded(6.0)
        .fill(look.hover)
        .role("img")
        .label(one.spoken())
        .help(detail(one, bar.now))
        .child(layer().child(fill).children(tick))
        .child(layer().child(words))
}

fn window_card(
    look: &Look,
    pool: &pools::Pool,
    window: &pools::PoolWindow,
    now: Millis,
    wide: bool,
) -> El {
    let ink = provider(&pool.driver).map_or(look.title, |one| color(look, one));
    let named = window.columns.len() > 1;
    let bars = window.columns.iter().enumerate().map(|(at, column)| {
        let bar = Bar {
            key: format!("usage-limit-{}-{}-{at}", pool.driver, window.key),
            ink,
            named,
            now,
        };
        match column {
            pools::Column::Segment(one) => segment(look, &bar, one),
            pools::Column::Cap(name) => row()
                .w(0.0)
                .grow(1.0)
                .h(BAR)
                .px(8.0)
                .gap(6.0)
                .items_center()
                .radius(6.0)
                .border(1.0, look.line)
                .children(
                    name.as_deref()
                        .map(|name| text(name).font(TINY).color(look.muted).truncate()),
                )
                .child(text("$0 cap").font(TINY).color(look.muted)),
            pools::Column::Empty => el().w(0.0).grow(1.0),
        }
    });
    let label = window.label.as_deref();
    let pace = window.pace.map(|one| match one {
        Pace::Ahead => ", ahead of pace",
        Pace::On => ", on pace",
        Pace::Under => ", under pace",
    });
    let spoken = format!(
        "{}: {}{}",
        label.unwrap_or(limits::driver_name(&pool.driver)),
        limits::share_words(window.remaining),
        pace.unwrap_or_default()
    );
    let side = col()
        .gap(4.0)
        .children(label.map(|label| text(label).font(SMALL_MEDIUM).color(look.text)))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    text(format!("{}%", limits::share_shown(window.remaining)))
                        .font(PERCENT)
                        .color(look.title),
                )
                .child(
                    text(if limits::shows_used() { "used" } else { "left" })
                        .font(SMALL)
                        .color(look.muted),
                )
                .children(window.pace.map(|pace| pace_icon(look, pace))),
        )
        .children(window.refill.as_ref().map(|(percent, within)| {
            text(format!("+{percent}% in {within}"))
                .font(TINY)
                .color(look.muted)
        }));
    let bars = row().gap(4.0).children(bars);
    let top = if wide {
        row()
            .gap(24.0)
            .items_center()
            .child(side.w(SIDE))
            .child(bars.grow(1.0).min_w(0.0))
    } else {
        col().gap(12.0).child(side).child(bars)
    };
    let named = format!("usage-card-{}-{}", pool.driver, window.key);
    card(look)
        .key(named)
        .role("group")
        .label(spoken)
        .child(top)
        .children(
            window
                .description
                .map(|words| text(words).font(TINY).color(look.muted).wrap()),
        )
}

/// Opens a provider's own page about its usage.
fn manage(look: &Look, key: String, url: &str) -> El {
    let url = url.to_owned();
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label("Manage usage")
        .h(26.0)
        .px(8.0)
        .gap(6.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(text("Manage usage").font(TINY_MEDIUM).color(look.muted))
        .child(icon(&icons::EXTERNAL, 12.0).color(look.muted))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let page = url.starts_with("https://") || url.starts_with("http://");
            if !(page && tx.open_url(&url).is_ok())
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(url.to_string()));
            }
        })
}

fn pool_section(
    look: &Look,
    view: &pools::View,
    pool: &pools::Pool,
    now: Millis,
    wide: bool,
) -> El {
    let links = { view.links.iter() }.filter(|link| link.driver == pool.driver);
    let heading = row()
        .key(format!("usage-pool-{}", pool.driver))
        .min_h(28.0)
        .gap(8.0)
        .items_center()
        .child(mark(look, &pool.driver))
        .child(
            text(limits::driver_name(&pool.driver))
                .role("heading")
                .font(SMALL_MEDIUM)
                .color(look.text),
        )
        .children((pool.accounts > 1).then(|| {
            text(format!("{} accounts, pooled", pool.accounts))
                .font(TINY)
                .color(look.muted)
        }))
        .children(links.map(|link| {
            manage(look, format!("usage-manage-{}", link.driver), &link.url).help(link_words(link))
        }));
    let named = format!("usage-section-{}", pool.driver);
    col().key(named).gap(10.0).child(heading).children(
        pool.windows
            .iter()
            .map(|window| window_card(look, pool, window, now, wide)),
    )
}

/// Why the limits are to be seen elsewhere, and for which accounts.
fn link_words(link: &pools::Link) -> String {
    let message = if link.url == "https://chatgpt.com/#settings/Usage" {
        Some(
            "talia cannot show limits for ChatGPT connections. View your usage in ChatGPT, or use \
             a Codex CLI subscription login to see limits here.",
        )
    } else {
        link.message.as_deref()
    };
    let mut words: Vec<&str> = message.into_iter().collect();
    let accounts = link.accounts.join(", ");
    words.push(&accounts);
    words.join("\n")
}

fn quota_card(look: &Look, at: usize, source: &pools::Quotas) -> El {
    let accounts = source.accounts.iter().map(|(label, windows)| {
        let lines = windows.iter().map(|(name, left, resets)| {
            let said = [Some(limits::share_words(*left)), resets.clone()];
            let said: Vec<_> = said.into_iter().flatten().collect();
            row()
                .justify_between()
                .gap(12.0)
                .role("listitem")
                .label(format!("{name}: {}", said.join(", ")))
                .child(text(name.as_str()).font(SMALL).color(look.muted))
                .child(text(said.join("  ")).font(SMALL).color(look.muted))
        });
        col()
            .gap(4.0)
            .child(text(label.as_str()).font(SMALL_MEDIUM).color(look.text))
            .children(lines)
    });
    card(look)
        .key(format!("usage-quota-{at}"))
        .child(
            text(source.label.as_str())
                .role("heading")
                .font(SMALL_MEDIUM)
                .color(look.text),
        )
        .children(accounts)
}

fn link_card(look: &Look, link: &pools::Link) -> El {
    let named = format!("usage-link-{}", link.driver);
    card(look).key(named).child(
        row()
            .gap(12.0)
            .items_center()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(4.0)
                    .child(
                        text(link.label.as_str())
                            .role("heading")
                            .font(SMALL_MEDIUM)
                            .color(look.text),
                    )
                    .child(text(link_words(link)).font(TINY).color(look.muted).wrap()),
            )
            .child(manage(
                look,
                format!("usage-manage-{}", link.driver),
                &link.url,
            )),
    )
}

fn empty(look: &Look, noticed: bool) -> El {
    let words = if noticed {
        "Sign in to a supported provider to view subscription limits here."
    } else {
        "No provider on the selected environments reports subscription limits."
    };
    col()
        .key("usage-notice")
        .role("status")
        .label("No limits to show")
        .w_full()
        .py(64.0)
        .gap(8.0)
        .items_center()
        .child(icon(&icons::GAUGE, 22.0).color(look.faint))
        .child(text("No limits to show").font(TITLE).color(look.text))
        .child(
            text(words)
                .font(SMALL)
                .color(look.muted)
                .wrap()
                .max_w(380.0),
        )
}

/// The tab's parts, from the top, over the chosen machines. None while none has said anything.
pub fn body(app: &App, look: &Look, main: &Main, wide: bool) -> Option<Vec<El>> {
    let now = main.usage.limits_now();
    let hidden: Vec<&str> = main.usage.hidden().iter().map(|one| one.driver()).collect();
    let machines = app.usage_machines();
    let several = machines.len() > 1;
    let mut places = Vec::new();
    let mut missing = Vec::new();
    for one in machines.iter().filter(|one| one.chosen) {
        let screen = one.main.filter(|main| main.server_config().loaded());
        let connected =
            screen.is_some_and(|main| matches!(main.view.connection, Connection::Connected { .. }));
        if let Some(screen) = screen {
            places.push(pools::Place {
                id: &one.id,
                label: &one.label,
                config: screen.server_config().value(),
            });
        }
        // Of one machine the window itself says that it is not connected.
        if several && !connected {
            missing.push(if screen.is_some() {
                format!(
                    "{}: Not connected; its limits are those it last said.",
                    one.label
                )
            } else {
                format!("{}: Not connected; its limits are not shown.", one.label)
            });
        }
    }
    let left_out = missing.into_iter().enumerate().map(|(at, words)| {
        text(words)
            .key(format!("usage-left-out-{at}"))
            .role("status")
            .font(SMALL)
            .color(look.muted)
            .wrap()
    });
    if places.is_empty() {
        let left_out: Vec<El> = left_out.collect();
        return (!left_out.is_empty()).then_some(left_out);
    }
    let view = pools::read(&places, &hidden, now);
    let noticed = notices(look, &view.notices);
    let mut parts: Vec<El> = left_out.collect();
    if !view.has_limits() {
        let none = view.notices.is_empty();
        // What came of a credit is said also where no limit is left to show.
        parts.extend(crate::usage_credit_view::card(app, look, main));
        parts.extend(noticed);
        parts.push(empty(look, !none));
        return Some(parts);
    }
    parts.extend(
        view.pools
            .iter()
            .map(|pool| pool_section(look, &view, pool, now, wide)),
    );
    // Over the bars: it is what there is to do here.
    if let Some(card) = crate::usage_credit_view::card(app, look, main) {
        parts.insert(0, card);
    }
    let quotas = view.quotas.iter().enumerate();
    parts.extend(quotas.map(|(at, source)| quota_card(look, at, source)));
    let placed = |link: &pools::Link| view.pools.iter().any(|pool| pool.driver == link.driver);
    parts.extend(
        { view.links.iter() }
            .filter(|link| !placed(link))
            .map(|link| link_card(look, link)),
    );
    parts.extend(noticed);
    Some(parts)
}
