//! The provider's limits: their rows in the details card ("Usage limits" of the web app).

use rune::{Color, El, Icon, col, icon, row, text};
use talia_native_client::limits::{self, Group, Row, Tone};
use talia_native_client::time::Millis;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::panel::CARD;

/// The session and week rows of the card, or none where the server never reported limits.
pub fn section(look: &Look, app: &App, main: &Main, now: Millis) -> Option<El> {
    let live = main.limits_details(now).map(|details| (details, None));
    let (details, read) = live.or_else(|| {
        let (details, read) = main.limits_kept(now)?;
        Some((details, Some(LastRead::at(read, now))))
    })?;
    let read = read.as_ref();
    let mut rows = Vec::new();
    if details.needs_access {
        rows.push(access(look, main));
    }
    rows.extend(details.unavailable.as_deref().map(|why| status(look, why)));
    for (index, group) in details.groups.iter().enumerate() {
        let windows = group
            .rows
            .iter()
            .map(|one| window(look, (app, main), group, one, now, read));
        if group.plain {
            rows.extend(windows);
            continue;
        }
        let at_first = group.shut.weekly.is_none();
        let open = main.limits_open(&group.key, at_first);
        rows.push(fold(look, details.one_provider, group, index, open, read));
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

/// A row: before its first and after its last part, its icon, and between two parts.
const SIDE: f32 = 10.0;
const SIGN: f32 = 16.0;
const GAP: f32 = 10.0;
/// Between the words of a name, and between those of a share with its sign.
const INNER: f32 = 6.0;
const SHARE: f32 = 4.0;
const AHEAD: f32 = 12.0;
/// What the card has around its rows on both sides together, and a point to spare.
const AROUND: f32 = 17.0;

/// A row of the card with its icon.
fn line(look: &Look, sign: &'static Icon) -> El {
    row()
        .h(28.0)
        .px(SIDE)
        .gap(GAP)
        .items_center()
        .radius(8.0)
        .child(icon(sign, SIGN).color(look.muted))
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

/// When the window is reset, as the usage page says it: "now" in the last minute.
fn refill(one: &Row, now: Millis) -> Option<String> {
    let (_, at) = one.reset.as_ref()?;
    Some(if at - now >= 60_000 {
        format!("↻ {}", limits::duration(at - now))
    } else {
        "↻ now".to_owned()
    })
}

/// Whether the time stands in the row without cutting the name.
fn refill_fits(one: &Row, refill: &str) -> bool {
    let wide = |words: &str, font| rune::text::measure(words, &[], font, None).0;
    let share = format!("{}%", limits::share_shown(one.left));
    let name = wide(&one.label, SMALL_MEDIUM)
        + (one.who.as_deref()).map_or(0.0, |who| INNER + wide(who, SMALL));
    let ahead = if one.ahead { AHEAD + SHARE } else { 0.0 };
    let share = ahead + wide(&share, SMALL_MEDIUM) + SHARE + wide(used_word(), SMALL);
    let taken = 2.0 * SIDE + SIGN + 3.0 * GAP;
    taken + name + wide(refill, TINY) + share <= CARD - AROUND
}

/// When the numbers that this device kept were read.
struct LastRead {
    /// For the hint and a screen reader.
    whole: String,
    /// For the row.
    short: String,
}

impl LastRead {
    fn at(read: Millis, now: Millis) -> Self {
        Self {
            whole: format!("Last read: {}", limits::clock_time(read, now)),
            short: format!("read {}", limits::short_time(read, now)),
        }
    }
}

/// One window: its name, when it is reset where there is room, and how much of it is left.
/// `read`: when that was read, of what this device kept.
fn window(
    look: &Look,
    (app, main): (&App, &Main),
    group: &Group,
    one: &Row,
    now: Millis,
    read: Option<&LastRead>,
) -> El {
    let at = |then| limits::clock_time(then, now);
    let mut help = vec![one.title.clone(), group.label.clone()];
    help.extend(one.account.clone());
    help.extend(one.timing(at));
    help.extend(one.runs_out.clone());
    help.extend(read.map(|read| read.whole.clone()));
    help.push("Open usage".to_owned());
    let name = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(INNER)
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
    // In the place of the time of the reset, so that nobody takes the number for one of now. Where
    // the reset has passed there is no number, and what stands there needs the room.
    let old = read
        .filter(|_| !one.passed)
        .map(|read| read.short.as_str())
        .filter(|words| refill_fits(one, words))
        .map(|words| text(words).key("limit-read").font(TINY).color(look.muted));
    let time = refill(one, now)
        .filter(|words| read.is_none() && refill_fits(one, words))
        .map(|words| {
            // The settings cover the card, which is drawn all the same. Another key, so that the
            // time comes anew once they close.
            let covered = main.settings_page().is_some();
            app.card_times.set(!covered);
            text(words)
                .key(if covered {
                    "limit-time-covered"
                } else {
                    "limit-time"
                })
                .font(TINY)
                .color(look.muted)
                .on_mount(App::limits_time_came)
        });
    let share = row()
        .gap(SHARE)
        .items_center()
        .children(
            one.ahead
                .then(|| icon(&icons::TRENDING, AHEAD).color(look.waiting)),
        )
        // Behind a reset only that it was not read yet: with "reset" before it the name is cut. The
        // whole is in the hint and for a screen reader.
        .children((!one.passed).then(|| {
            text(format!("{}%", limits::share_shown(one.left)))
                .font(SMALL_MEDIUM)
                .color(ink(look, one.tone, read))
        }))
        .child(
            text(if one.passed {
                limits::not_read(one.checks)
            } else {
                used_word()
            })
            .font(SMALL)
            .color(look.muted),
        );
    line(look, kind_sign(one.weekly))
        .key(format!("limit-{}", one.key))
        .label(match read {
            Some(read) => format!("{}. {}", one.spoken(at), read.whole),
            None => one.spoken(at),
        })
        .help(help.join("\n"))
        .hover_fill(look.hover)
        .role("link")
        .focusable(true)
        .on_press(open_limits)
        .child(name)
        .children(old)
        .children(time)
        .child(share)
}

/// The row that shows and hides the windows of a group, and says the nearest while they are hidden.
fn fold(
    look: &Look,
    one_provider: bool,
    group: &Group,
    index: usize,
    open: bool,
    read: Option<&LastRead>,
) -> El {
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
        // As in a row: the word behind them says it, and the name has the room.
        let unread = weekly.is_some() && group.shut.shares.iter().all(|one| one.passed);
        for one in &group.shut.shares {
            let label = &one.label;
            let share = if one.passed {
                limits::RESET.to_owned()
            } else {
                format!("{}%", limits::share_shown(one.left))
            };
            // Without a week the name of each window is read out before its share.
            spoken.push(match weekly {
                Some(_) => share.clone(),
                None => format!("{label} {share}"),
            });
            if !unread {
                shown.push(
                    text(share)
                        .font(SMALL_MEDIUM)
                        .color(ink(look, one.tone, read)),
                );
            }
        }
        // The word is drawn once, so it is read once, behind the last share.
        let word = match group.shut.shares.last() {
            Some(one) if one.passed => limits::not_read(one.checks),
            _ => used_word(),
        };
        if let Some(last) = spoken.last_mut() {
            *last = format!("{last} {word}");
        }
        if weekly.is_some() {
            shown.push(text(word).font(SMALL).color(look.muted));
        }
        if group.shut.more > 0 {
            let more = format!("+{}", group.shut.more);
            spoken.push(more.clone());
            shown.push(text(more).font(SMALL).color(look.muted));
        }
        spoken.extend(read.map(|read| read.whole.clone()));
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
    let whole = line(look, kind_sign(weekly.is_some()));
    { read.map(|read| read.whole.as_str()).into_iter() }
        .fold(whole, El::help)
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
    // Whether it may is the server's to say, and no word stands there that it would take back.
    let known = !main.draws_kept() && main.says_who_manages();
    let asks = main.may_set_up_usage();
    let name = line(look, &icons::CLOCK)
        .key("limits-access")
        .role("link")
        .focusable(true)
        .label(if may || !known {
            "Limits"
        } else {
            "Limits: Unavailable"
        })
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
        .children(
            (known && !may).then(|| text("Unavailable").font(SMALL_MEDIUM).color(look.muted)),
        );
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
                    && let Some(instance) = main.usage_account().map(|(one, _)| one)
                {
                    main.open_settings(Page::Providers);
                    main.show_provider(&instance);
                }
            })
            .child(text("Set up").font(TINY_MEDIUM).color(look.title))
    });
    row().items_center().child(name).children(set_up)
}

/// The usage page, which begins with the limits, as a press on a row of the card opens it.
pub(crate) fn open_limits(app: &mut App) {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.open_usage(now);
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

/// The colour of a share that runs short. One that is not of now is grey.
fn ink(look: &Look, tone: Tone, read: Option<&LastRead>) -> Color {
    match tone {
        _ if read.is_some() => look.muted,
        Tone::Plain => look.title,
        Tone::Warning => look.waiting,
        Tone::Error => look.failed,
    }
}
