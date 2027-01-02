//! The limits, on top of the usage page (`UsageMeters.tsx`): for each provider a card with a low row
//! for each window: what is left of it over all logins, and a bar with a part for each login.

use crate::app::notices::Notice;
use rune::tok::TextStyle;
use rune::{Color, El, Icon, LineCap, Shape, Tx, col, el, hex, icon, row, text};
use talia_native_client::connection::State as Connection;
use talia_native_client::limits::{self, Pace};
use talia_native_client::usage::{Provider, pools};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::usage_credit::Told;
use crate::app::usage_segment::part_of;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::usage_chart::color;
use crate::{agent_sign, icons, usage_credit_view, usage_segment_view};

const PERCENT: TextStyle = TextStyle::new(20.0, 600.0);
/// The column beside the bars, and what is between them.
const SIDE: f32 = 216.0;
const BESIDE: f32 = 24.0;
const PADDING: f32 = 16.0;
const BAR: f32 = 32.0;
/// Between the parts of a bar.
const GAP: f32 = 4.0;
/// One of several parts that is narrower than this has no words: its pop-up says them
/// (`SEGMENT_LABEL_MIN_WIDTH` of refurnish's `UsageMeters.tsx`).
const WORDS: f32 = 72.0;
/// Before and after the words of a part, and between two of them.
const EDGE: f32 = 8.0;
const APART: f32 = 6.0;
/// What a name asks for at the most: a longer one is cut there, as in refurnish (`max-width: 9em`).
const NAME: f32 = 99.0;
/// The sign of the banked credits with what follows it, and the box around them and the reset.
const TICKET: f32 = 14.0;
const CHIP: f32 = 12.0;
/// How far the mark of the pace reaches into a part from above and from below. Between the two
/// stand the words.
const NOTCH: f32 = 6.0;
const HATCH: f32 = 7.0;

pub(crate) fn provider(driver: &str) -> Option<Provider> {
    Provider::ALL.into_iter().find(|one| one.driver() == driver)
}

pub(crate) fn mark(look: &Look, driver: &str) -> El {
    let sign = agent_sign::logo(look, driver, 16.0);
    if driver == "claudeAgent" {
        sign.color(hex("#d97757").unwrap_or(look.claude))
    } else {
        sign
    }
}

fn card(look: &Look) -> El {
    col()
        .padding(PADDING)
        .gap(12.0)
        .radius(values::ROW_CARD)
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

pub(crate) fn pace_words(pace: Pace) -> &'static str {
    match pace {
        Pace::Ahead => "Ahead of pace: spending faster than the window elapses",
        Pace::On => "On pace with the window",
        Pace::Under => "Under pace: headroom left for the rest of the window",
    }
}

pub(crate) fn pace_icon(look: &Look, pace: Pace) -> El {
    let sign: &'static Icon = match pace {
        Pace::Ahead => &icons::TRENDING_UP,
        Pace::On => &icons::GAUGE,
        Pace::Under => &icons::TRENDING_DOWN,
    };
    let words = pace_words(pace);
    el().role("img")
        .label(words)
        .help(words)
        .child(icon(sign, 14.0).color(look.muted))
}

/// A layer over the whole of a bar.
pub(crate) fn layer() -> El {
    row().absolute(0.0, 0.0).w_full().h_full()
}

/// A share of a layer's width.
#[expect(clippy::cast_possible_truncation, reason = "a share of a width")]
pub(crate) fn share(of_hundred: f64) -> El {
    el().w(0.0).grow(of_hundred.max(0.0) as f32).h_full()
}

/// Stripes from the bottom left to the top right, one every seven points (`hatchPattern`).
fn hatch(ink: Color) -> El {
    layer().shape_with(move |[width, height], _| {
        let mut shape = Shape::new();
        let mut foot = -height;
        while foot < width {
            // Only the part of the stripe that is inside.
            let (from, to) = ((-foot).max(0.0), height.min(width - foot));
            if from < to {
                let (start, end) = ([foot + from, height - from], [foot + to, height - to]);
                shape = shape.line(start, end, 1.0, LineCap::Butt, ink.alpha(0.2));
            }
            foot += HATCH;
        }
        shape
    })
}

fn wide(words: &str) -> f32 {
    rune::text::measure(words, &[], TINY_MEDIUM, None).0
}

/// What a name and what is said after it need of a part. The room after them is a child too, with a
/// gap of its own before it.
fn asked(name: &str, said: &str) -> f32 {
    let said = if said.is_empty() {
        0.0
    } else {
        APART + wide(said)
    };
    2.0 * EDGE + wide(name).min(NAME) + APART + said
}

/// `reset` instead of a number that is from before it.
fn percent(one: &pools::Segment) -> String {
    if one.window.passed {
        return limits::RESET.to_owned();
    }
    format!("{}%", limits::share_shown(one.remaining))
}

/// What a part says behind its name. Nothing after a reset: that it was not read yet stands in the
/// place of its time, and the name needs the room.
fn behind_name(one: &pools::Segment) -> String {
    if one.window.passed {
        return String::new();
    }
    percent(one)
}

/// Whether every account of a bar has room for its name. Cut short, names that begin alike cannot be
/// told apart, and a name on some parts only would say that the others have none.
fn names_fit(columns: &[pools::Column], width: f32) -> bool {
    columns.iter().all(|column| match column {
        pools::Column::Segment(one) => asked(&one.who(), &behind_name(one)) <= width,
        pools::Column::Cap(Some(name)) => asked(name, NO_CAP) <= width,
        pools::Column::Cap(None) | pools::Column::Empty => true,
    })
}

const NO_CAP: &str = "$0 cap";

/// When an account's limit is reset, as short as it goes: "now" in the last minute and after it,
/// for which the pop-up has a sentence. None for a window that has not begun.
fn reset(one: &pools::Segment) -> Option<&str> {
    let words = one.refill.as_deref().filter(|words| !words.is_empty())?;
    Some(if words.starts_with('↻') || one.window.passed {
        words
    } else {
        "↻ now"
    })
}

/// The room of a part after its name and its share, for what else is told in it.
fn free(one: &pools::Segment, width: f32, several: bool, named: bool) -> f32 {
    let mut free = width - 2.0 * EDGE - 2.0 * APART - CHIP;
    if named {
        let who = if several {
            one.who()
        } else {
            limits::driver_name(&one.driver).to_owned()
        };
        free -= wide(&who).min(NAME);
    }
    if several {
        let said = if named {
            behind_name(one)
        } else {
            percent(one)
        };
        if !said.is_empty() {
            free -= wide(&said) + if named { APART } else { 0.0 };
        }
    }
    free
}

/// Where the times of the resets of several accounts stand. All of a bar in one way, so that one
/// without a time is an account that has none.
#[derive(Clone, Copy, PartialEq)]
enum Resets {
    /// Behind the name and the share.
    Inside,
    /// Each under its part.
    Under,
    /// The parts do not name their accounts, or one of them is narrower than its time: a list under
    /// the bar says whose is what.
    Listed,
}

impl Resets {
    fn of(columns: &[pools::Column], width: f32, named: bool) -> Self {
        let all = |room: &dyn Fn(&pools::Segment) -> f32| {
            columns.iter().all(|column| match column {
                pools::Column::Segment(one) => {
                    reset(one).is_none_or(|words| wide(words) <= room(one))
                }
                pools::Column::Cap(_) | pools::Column::Empty => true,
            })
        };
        let behind = |one: &pools::Segment| {
            let credits = match one.credits {
                0 => 0.0,
                some => wide(&some.to_string()) + TICKET + APART,
            };
            free(one, width, true, true) - credits
        };
        if !named || !all(&|_| width - EDGE) {
            Self::Listed
        } else if all(&behind) {
            Self::Inside
        } else {
            Self::Under
        }
    }
}

/// The times of the resets, each under its part. What reads the screen aloud has them with the part.
fn under(look: &Look, columns: &[pools::Column]) -> Option<El> {
    let times: Vec<_> = { columns.iter() }
        .map(|column| match column {
            pools::Column::Segment(one) => reset(one),
            pools::Column::Cap(_) | pools::Column::Empty => None,
        })
        .collect();
    times.iter().any(Option::is_some).then(|| {
        let times = times.into_iter().map(|time| {
            let time = time.map(|words| text(words).font(TINY).color(look.muted));
            row().w(0.0).grow(1.0).min_w(0.0).pl(EDGE).children(time)
        });
        row().gap(GAP).a11y_hidden().children(times)
    })
}

/// Every account with its share and its reset, in columns as wide as the longest needs.
fn listed(look: &Look, columns: &[pools::Column], room: f32) -> El {
    let accounts = columns.iter().filter_map(|column| match column {
        pools::Column::Segment(one) => Some((one.who(), percent(one), reset(one))),
        pools::Column::Cap(Some(name)) => Some((name.clone(), NO_CAP.to_owned(), None)),
        pools::Column::Cap(None) | pools::Column::Empty => None,
    });
    let accounts: Vec<_> = accounts.collect();
    let needs = |(who, has, time): &(String, String, Option<&str>)| {
        let time = time.map_or(0.0, |time| APART + wide(time));
        // What follows it in the next column stands apart from it.
        (wide(who) + APART + wide(has) + time + 2.0 * EDGE).ceil()
    };
    let widest = accounts.iter().map(needs).fold(0.0, f32::max).min(room);
    let accounts = accounts.into_iter().map(|(who, has, time)| {
        let who = text(who).font(TINY).color(look.muted);
        row()
            .w(widest)
            .gap(APART)
            .child(who.min_w(0.0).truncate())
            .child(text(has).font(TINY_MEDIUM).color(look.text))
            .children(time.map(|time| text(time).font(TINY).color(look.muted)))
    });
    row().flex_wrap().a11y_hidden().children(accounts)
}

struct Bar {
    key: String,
    /// What its pop-up is known by.
    part: String,
    open: bool,
    ink: Color,
    /// More than one login stands side by side: each says what it has.
    several: bool,
    /// And which it is, where there is room for all their names.
    named: bool,
    /// The reset is told elsewhere, for all the parts of the bar.
    apart: bool,
    width: f32,
}

fn ticket(look: &Look, credits: u64) -> El {
    row()
        .gap(2.0)
        .items_center()
        .child(icon(&icons::TICKET, 12.0).color(look.text))
        .child(text(credits.to_string()).font(TINY_MEDIUM).color(look.text))
}

fn segment(look: &Look, bar: &Bar, one: &pools::Segment) -> El {
    let ink = one.accent.as_deref().and_then(hex).unwrap_or(bar.ink);
    let left = f64::from(one.remaining);
    // Nothing is known of it but that it was reset.
    let full = ink.alpha(if one.window.passed { 0.15 } else { 0.35 });
    // What the reset brings back, hatched over what is spent.
    let back = if one.restores > 0 {
        one.refills.min(100.0 - left)
    } else {
        0.0
    };
    // Consumed: the bar fills, and what the reset gives back is the hatched stretch at its end.
    let fill = if limits::shows_used() {
        let used = 100.0 - left;
        layer()
            .child(share(used - back).fill(ink.alpha(0.35)))
            .child(share(back).fill(ink.alpha(0.35)).child(hatch(ink)))
            .child(share(left))
    } else {
        layer()
            .child(share(left).fill(full))
            .child(share(100.0 - left - back))
            .child(share(back).child(hatch(ink)))
    };
    // At the edges only: across the middle it would lie over a word.
    let tick = one.time_left.map(|time| {
        let time = f64::from(limits::share_shown(time).clamp(2, 98));
        let notch = || el().w(2.0).h(NOTCH).fill(look.title);
        layer()
            .child(share(time))
            .child(
                col()
                    .key(format!("{}:pace", bar.key))
                    .h_full()
                    .justify_between()
                    .child(notch())
                    .child(notch()),
            )
            .child(share(100.0 - time))
    });
    let who = if bar.several {
        one.who()
    } else {
        limits::driver_name(&one.driver).to_owned()
    };
    let has = bar.several.then(|| {
        if bar.named {
            behind_name(one)
        } else {
            percent(one)
        }
    });
    let has = has.filter(|has| !has.is_empty());
    // What is told beside the name and the share, as far as there is room.
    let mut free = free(one, bar.width, bar.several, bar.named);
    let mut fits = |words: &str, sign: f32| {
        let left = free - wide(words) - sign;
        let fits = left >= 0.0;
        if fits {
            free = left - APART;
        }
        fits
    };
    let credits = one.credits > 0 && fits(&one.credits.to_string(), TICKET);
    let refill = if bar.several {
        reset(one).filter(|_| !bar.apart)
    } else {
        one.refill.as_deref()
    };
    let refill = refill.filter(|words| !words.is_empty() && fits(words, 0.0));
    let chip = (refill.is_some() || credits).then(|| {
        row()
            .px(CHIP / 2.0)
            .h(18.0)
            .radius(4.0)
            .gap(APART)
            .items_center()
            .fill(look.raised.alpha(0.85))
            .children(refill.map(|words| text(words).font(TINY).color(look.text)))
            .children(credits.then(|| ticket(look, one.credits)))
    });
    let words = (!bar.several || bar.width >= WORDS).then(|| {
        layer()
            .px(EDGE)
            .gap(APART)
            .items_center()
            .children({ bar.named }.then(|| {
                text(who)
                    .font(TINY_MEDIUM)
                    .color(look.text)
                    .min_w(0.0)
                    .truncate()
            }))
            .children(has.map(|has| text(has).font(TINY_MEDIUM).color(look.title)))
            .child(el().grow(1.0))
            .children(chip)
    });
    let bar = usage_segment_view::trigger(el().key(bar.key.as_str()), &bar.part, bar.open);
    bar.w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h(BAR)
        .clip_rounded(6.0)
        .fill(look.hover)
        .label(one.spoken())
        .child(layer().child(fill).children(tick))
        .children(words.map(|words| layer().child(words)))
}

/// Says whose cap it is, for which a narrow part has no room.
fn cap_named(part: El, name: Option<&str>) -> El {
    let Some(name) = name else {
        return part;
    };
    let words = format!("{name}: $0 cap");
    part.role("img").label(words.as_str()).help(words)
}

/// How the rows are laid out.
#[derive(Clone, Copy)]
struct Room {
    /// The bars stand beside the figure.
    wide: bool,
    /// How wide a bar is.
    bar: f32,
}

impl Room {
    fn new(width: f32, wide: bool) -> Self {
        let beside = if wide { SIDE + BESIDE } else { 0.0 };
        Self {
            wide,
            bar: width - 2.0 * PADDING - beside,
        }
    }

    /// How wide each of `count` parts of a bar is.
    #[expect(clippy::cast_precision_loss, reason = "a few logins")]
    fn part(self, count: usize) -> f32 {
        let count = count.max(1) as f32;
        (self.bar - GAP * (count - 1.0)) / count
    }
}

#[expect(clippy::too_many_arguments, reason = "all of it is of one card")]
fn window_row(
    app: &App,
    look: &Look,
    main: &Main,
    pool: &pools::Pool,
    window: &pools::PoolWindow,
    room: Room,
    told: Vec<El>,
    over: &mut Vec<El>,
) -> El {
    let ink = provider(&pool.driver).map_or(look.title, |one| color(look, one));
    let several = window.columns.len() > 1;
    let part_width = room.part(window.columns.len());
    let named = !several || (part_width >= WORDS && names_fit(&window.columns, part_width));
    let resets = several.then(|| Resets::of(&window.columns, part_width, named));
    let bars = window.columns.iter().enumerate().map(|(at, column)| {
        let key = format!("usage-limit-{}-{}-{at}", pool.driver, window.key);
        match column {
            pools::Column::Segment(one) => {
                let part = part_of(&pool.driver, &window.key, &one.login);
                let shown = main.usage_segment().filter(|(open, _)| *open == part);
                if let Some((_, pressed)) = shown {
                    usage_segment_view::pop_up(
                        app,
                        look,
                        main,
                        one,
                        &window.key,
                        &part,
                        &key,
                        pressed,
                        over,
                    );
                }
                let open = shown.is_some();
                segment(
                    look,
                    &Bar {
                        key,
                        part,
                        open,
                        ink,
                        several,
                        named,
                        apart: resets.is_some_and(|resets| resets != Resets::Inside),
                        width: part_width,
                    },
                    one,
                )
            }
            pools::Column::Cap(name) => cap_named(row(), name.as_deref())
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .h(BAR)
                .px(EDGE)
                .gap(APART)
                .items_center()
                .radius(values::CHIP)
                .border(1.0, look.line)
                .children({ name.as_deref() }.filter(|_| named).map(|name| {
                    text(name)
                        .font(TINY)
                        .color(look.muted)
                        .min_w(0.0)
                        .truncate()
                }))
                .children(
                    (!several || part_width >= WORDS)
                        .then(|| text(NO_CAP).font(TINY).color(look.muted).truncate()),
                ),
            pools::Column::Empty => el().w(0.0).grow(1.0),
        }
    });
    let resets = match resets {
        Some(Resets::Under) => under(look, &window.columns),
        Some(Resets::Listed) => Some(listed(look, &window.columns, room.bar)),
        Some(Resets::Inside) | None => None,
    };
    let resets =
        resets.map(|one| one.key(format!("usage-limit-resets-{}-{}", pool.driver, window.key)));
    let bars = col()
        .gap(GAP)
        .child(row().gap(GAP).children(bars))
        .children(resets);
    let label = window.label.as_deref();
    let pace = window.pace.map(|one| match one {
        Pace::Ahead => ", ahead of pace",
        Pace::On => ", on pace",
        Pace::Under => ", under pace",
    });
    let spoken = format!(
        "{}: {}{}",
        label.unwrap_or(limits::driver_name(&pool.driver)),
        if window.passed {
            limits::after_reset(window.checks).to_owned()
        } else {
            limits::share_words(window.remaining)
        },
        pace.unwrap_or_default()
    );
    let name = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(1.0)
        .children(label.map(|label| text(label).font(SMALL_MEDIUM).color(look.text).wrap()))
        .children(window.refill.as_ref().map(|(percent, within)| {
            text(format!("+{percent}% in {within}"))
                .font(TINY)
                .color(look.muted)
        }));
    let (share, word) = if window.passed {
        (limits::RESET.to_owned(), limits::not_read(window.checks))
    } else {
        let word = if limits::shows_used() { "used" } else { "left" };
        (format!("{}%", limits::share_shown(window.remaining)), word)
    };
    let figure = row()
        .gap(6.0)
        .items_center()
        // A number is large, a word is not. The row keeps its height when the number comes.
        .min_h(rune::text::measure("0", &[], PERCENT, None).1)
        .child(if window.passed {
            text(share).font(SMALL).color(look.title)
        } else {
            text(share).font(PERCENT).color(look.title)
        })
        .child(text(word).font(SMALL).color(look.muted))
        .children(window.pace.map(|pace| pace_icon(look, pace)));
    let side = row().gap(8.0).items_center().child(name).child(figure);
    let bars = col().gap(8.0).child(bars).children(told);
    let top = if room.wide {
        row()
            .gap(BESIDE)
            .items_center()
            .child(side.w(SIDE))
            .child(bars.grow(1.0).min_w(0.0))
    } else {
        col().gap(8.0).child(side).child(bars)
    };
    let named = format!("usage-card-{}-{}", pool.driver, window.key);
    col()
        .key(named)
        .px(PADDING)
        .py(10.0)
        .gap(6.0)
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
pub(crate) fn manage(look: &Look, key: String, url: &str) -> El {
    let url = url.to_owned();
    Button::new("Manage usage")
        .variant(Variant::GhostMuted)
        .size(Size::Compact)
        .trailing(&icons::EXTERNAL)
        .icon_size(12.0)
        .build(look.paint())
        .key(key)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let page = url.starts_with("https://") || url.starts_with("http://");
            if !(page && tx.open_url(&url).is_ok())
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(url.to_string()));
            }
        })
}

#[expect(clippy::too_many_arguments, reason = "all of it is of one provider")]
fn pool_section(
    app: &App,
    look: &Look,
    main: &Main,
    view: &pools::View,
    pool: &pools::Pool,
    room: Room,
    told: &[(Option<Place<'_>>, Told)],
    over: &mut Vec<El>,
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
    let rows = pool.windows.iter().enumerate().map(|(at, window)| {
        let here = Some((pool.driver.as_str(), window.key.as_str()));
        let told = { told.iter() }.filter(|(place, _)| *place == here);
        let told = told
            .map(|(_, one)| usage_credit_view::told(look, one))
            .collect();
        let row = window_row(app, look, main, pool, window, room, told, over);
        if at == 0 {
            return row;
        }
        row.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
    });
    let rows = card(look).padding(0.0).gap(0.0).children(rows);
    col()
        .key(named)
        .gap(6.0)
        .child(heading)
        .child(rows)
        .children(unread(app, look, main, pool))
}

/// Whose numbers are not of now, and from when they are: after a reading that the person asked for
/// and that failed, and where none came for long. Not while one runs.
fn unread(app: &App, look: &Look, main: &Main, pool: &pools::Pool) -> Option<El> {
    if !main.usage.limits_settled() {
        return None;
    }
    let now = main.usage.limits_now();
    let (failed, names, at) = pools::unread(pool, now, |one| app.limits_unread(one))?;
    let names = match names.as_slice() {
        [one, two, _, rest @ ..] if names.len() > 3 => {
            format!("{one}, {two} and {} more", rest.len() + 1)
        }
        [all @ .., last] if !all.is_empty() => format!("{} and {last}", all.join(", ")),
        all => all.concat(),
    };
    let at = limits::clock_time(at, now);
    let words = if failed {
        format!("Could not read {names} just now. Last read: {at}.")
    } else {
        format!("{names}: last read {at}.")
    };
    Some(
        text(words)
            .key(format!("usage-unread-{}", pool.driver))
            .role("status")
            .font(TINY)
            .color(look.muted)
            .wrap(),
    )
}

/// The provider and the window of a row.
type Place<'a> = (&'a str, &'a str);

/// The row in which it is said what came of a credit: that of the bar it was used from, or else
/// the first with a part of that login. None where the login has no part any more.
fn place_of<'a>(view: &'a pools::View, told: &Told) -> Option<Place<'a>> {
    let pool = view.pools.iter().find(|pool| pool.driver == told.driver)?;
    let has = |window: &&pools::PoolWindow| {
        window
            .columns
            .iter()
            .any(|column| matches!(column, pools::Column::Segment(one) if one.login == told.login))
    };
    let from = (pool.windows.iter()).find(|window| window.key == told.window && has(window));
    let window = from.or_else(|| pool.windows.iter().find(has))?;
    Some((&pool.driver, &window.key))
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
            let passed = { resets.as_deref() }
                .is_some_and(|words| [true, false].map(limits::after_reset).contains(&words));
            let share = (!passed).then(|| limits::share_words(*left));
            let said = [share, resets.clone()];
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
        .key("usage-no-limits")
        .role("status")
        .label("No limits to show")
        .w_full()
        .py(24.0)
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

/// Its parts, from the top, over the chosen machines. None while none has said anything. The
/// open pop-up of a bar goes into `over`. `width` is what a card has.
pub fn body(
    app: &App,
    look: &Look,
    main: &Main,
    width: f32,
    wide: bool,
    over: &mut Vec<El>,
) -> Option<Vec<El>> {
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
                checks: screen.limits_checks(true),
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
            .key(format!("usage-limits-left-out-{at}"))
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
    let told: Vec<_> = { app.credit_told().into_iter() }
        .map(|one| (place_of(&view, &one), one))
        .collect();
    // What came of a credit is said also where its login is not shown any more.
    let homeless = { told.iter() }.filter(|(place, _)| place.is_none());
    parts.extend(homeless.map(|(_, one)| usage_credit_view::told(look, one)));
    if !view.has_limits() {
        let none = view.notices.is_empty();
        parts.extend(noticed);
        parts.push(empty(look, !none));
        return Some(parts);
    }
    let room = Room::new(width, wide);
    parts.extend(
        view.pools
            .iter()
            .map(|pool| pool_section(app, look, main, &view, pool, room, &told, over)),
    );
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
