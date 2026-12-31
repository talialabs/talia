//! The usage page (`UsagePage.tsx`), in the place of the thread as the settings are: the limits of
//! every account and, under them, what the agents' sessions cost, or how many tokens they took, over a chosen span.

use rune::tok::TextStyle;
use rune::{Color, El, Icon, ScrollSpec, Tx, col, el, hex, icon, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::usage::{self, Model, PERIODS, Period, Provider, Segment, Usage};
use talia_native_parts::values;

use crate::app::usage::{Breakdown, ChartOf, Metric};
use crate::app::usage_many::{Machine, Status, Together, Totals};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::usage_chart::{chart, color, written};
use crate::usage_segment_view::BODY;
use crate::{agent_sign, settings_page, sidebar, tabs_view, usage_limits_view, usage_model_view};

const FIGURE: TextStyle = TextStyle::new(36.0, 600.0);
const BIG: TextStyle = TextStyle::new(16.0, 500.0);
const ASKS: TextStyle = TextStyle::new(22.0, 600.0);
/// A column of the table of models.
const COLUMN: f32 = 120.0;
/// The widest the page is read.
const CONTENT: f32 = 1040.0;
const GUTTER: f32 = 24.0;
/// A narrower page stacks what stands side by side.
const WIDE: f32 = 860.0;

/// The two parts of the page, by which the shortcuts find them.
pub(crate) const LIMITS: &str = "usage-limits";
pub(crate) const SPEND: &str = "usage-spend";

/// Below this width of the page the periods are a select, and below the second they have a line of
/// their own with the button beside them.
const SEGMENTED: f32 = 760.0;
const ONE_LINE: f32 = 500.0;

/// The page, by which it is told whether the keyboard is in it, and what it opens over the window.
const PANE: &str = "usage";
const OVER: &str = "usage-overlay";

/// Beside the list of the threads, in the place of the panes as the settings are, and what it opens
/// over the whole window.
pub fn view(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> [El; 2] {
    let look = app.look(dark);
    let (left, across) = settings_page::room(main, window.0);
    let wide = across >= WIDE;
    let mut layer = Vec::new();
    let together = app.usage_together();
    // Over the list of the threads the window's own buttons are in its corner.
    let covers = settings_page::covers_threads(main, window.0);
    let before = if covers {
        sidebar::WINDOW_BUTTONS
    } else {
        GUTTER
    };
    let header = header(look, main, &together, across - before + GUTTER, &mut layer);
    let width = across.min(CONTENT) - 2.0 * GUTTER;
    let parts = body(app, look, main, &together, width, wide, &mut layer);
    let details = { together.totals.as_ref() }
        .and_then(|totals| usage_model_view::dialog(app, look, main, totals));
    let pane = col()
        .key(PANE)
        .role("region")
        .label("Usage")
        .absolute(left, 0.0)
        .w(across)
        .h_full()
        .fill(look.panel)
        .hit()
        .focusable(true)
        .tab_index(-1)
        .on_escape(escape)
        .escape_band(crate::keys::SETTINGS)
        .child(el().key("usage-came").on_mount(came))
        .child(header.pl(before))
        .child(
            col()
                .key("usage-content")
                .grow(1.0)
                .min_h(0.0)
                .items_center()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .max_w(CONTENT)
                        .px(GUTTER)
                        .pt(22.0)
                        .pb(32.0)
                        .gap(28.0)
                        .children(parts),
                ),
        );
    let over = col()
        .key(OVER)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .children(layer)
        .children(details)
        .children(crate::usage_rest_view::dialog(app, look, main, window))
        .children(crate::usage_credit_view::question(app, look, main));
    [pane, over]
}

/// The page has the keyboard when it comes, and none of its controls gets it unasked. A login's
/// pop-up that comes with the page has it instead.
fn came(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.usage.stood = true;
        let pop_up = main.usage_segment().is_some_and(|(_, pressed)| pressed);
        tx.focus(if pop_up { BODY } else { PANE }, false);
    }
}

/// Escape leaves the page, but not from the list of the threads.
fn escape(app: &mut App, tx: &mut Tx) {
    if tx.focus_within("sidebar") {
        return;
    }
    if let Some(main) = app.main_mut() {
        main.leave_usage();
    }
}

/// Stands in the window while the page does not, and gives the keyboard back to what has it
/// without it.
pub(crate) fn away() -> El {
    el().key("usage-away")
        .on_mount(|app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            if std::mem::take(&mut main.usage.stood)
                && main.settings_page().is_none()
                && (tx.focused().is_none() || tx.focus_within(PANE) || tx.focus_within(OVER))
            {
                tabs_view::focus(main, tx);
            }
        })
}

fn button(look: &Look, key: &str, words: &str) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(words)
        .h(28.0)
        .px(10.0)
        .center()
        .radius(7.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .hover_fill(look.hover)
        .child(text(words).font(SMALL_MEDIUM).color(look.text))
}

/// The answer the page leans to.
fn primary(look: &Look, key: &str, words: &str) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(words)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(7.0)
        .fill(look.title)
        .child(text(words).font(SMALL_MEDIUM).color(look.raised))
}

fn tool(look: &Look, key: &str, sign: &'static Icon, name: &str) -> El {
    el().key(key)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .role("button")
        .focusable(true)
        .label(name)
        .help(name)
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
}

/// A choice of a few, side by side.
fn segments(look: &Look, name: &str, choices: Vec<El>) -> El {
    row()
        .key(name)
        .role("group")
        .label(name)
        .padding(2.0)
        .gap(2.0)
        .radius(9.0)
        .fill(look.hover)
        .children(choices)
}

fn segment(look: &Look, key: String, words: &str, on: bool) -> El {
    let one = row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(words)
        .checked(on)
        .h(24.0)
        .px(10.0)
        .center()
        .radius(7.0)
        .child(
            text(words)
                .font(TINY_MEDIUM)
                .color(if on { look.text } else { look.muted }),
        );
    if on {
        one.fill(look.raised).box_shadow(look.raised_shadow)
    } else {
        one.hover_fill(look.hover)
    }
}

/// "All providers", and the list that says which of them the page counts.
fn filter(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let hidden = main.usage.hidden().to_vec();
    let visible: Vec<Provider> = Provider::ALL
        .into_iter()
        .filter(|one| !hidden.contains(one))
        .collect();
    let words = match visible.as_slice() {
        _ if hidden.is_empty() => "All providers".to_owned(),
        [] => "No providers".to_owned(),
        [one] => one.label().to_owned(),
        several => format!("{} providers", several.len()),
    };
    let trigger = row()
        .key("usage-providers-trigger")
        .h(28.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .radius(7.0)
        .role("button")
        .focusable(true)
        .label(words.as_str())
        .hover_fill(look.hover)
        .child(
            text(words.as_str())
                .font(SMALL)
                .color(look.muted)
                .truncate(),
        )
        .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.faint));
    let pick = |hidden: Vec<Provider>| {
        move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.hide_usage_providers(hidden.clone());
            }
        }
    };
    let every = if hidden.is_empty() {
        Provider::ALL.to_vec()
    } else {
        Vec::new()
    };
    let mut menu = Menu::new("usage-providers")
        .label("Providers")
        .trigger(trigger)
        .open(main.usage.filtering())
        .item(
            MenuItem::new("All providers")
                .key("usage-providers-all")
                .checked(hidden.is_empty())
                .close_on_select(false)
                .on_select(pick(every)),
        )
        .separator();
    for provider in Provider::ALL {
        let on = !hidden.contains(&provider);
        let mut next = hidden.clone();
        if on {
            next.push(provider);
        } else {
            next.retain(|&one| one != provider);
        }
        menu = menu.item(
            MenuItem::new(provider.label())
                .key(format!("usage-providers-{}", provider.key()))
                .checked(on)
                .close_on_select(false)
                .lead(mark(look, provider, 14.0))
                .on_select(pick(next)),
        );
    }
    menu.on_toggle(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            let open = !main.usage.filtering();
            main.filter_usage(open);
        }
    })
    .on_close(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.filter_usage(false);
        }
    })
    .build(&look.kit, layer)
}

fn header(look: &Look, main: &Main, together: &Together, width: f32, layer: &mut Vec<El>) -> El {
    let period = if width >= SEGMENTED {
        period_segments(look, main)
    } else {
        period_select(look, main, layer)
    };
    let refresh = tool(look, "usage-refresh", &icons::RESET, "Refresh usage");
    // Off while the limits are read: a press would be lost, and a held credit waits for one. Not
    // while the sessions are counted, which may take minutes the first time.
    let refresh = if main.usage.limits_refreshing() {
        refresh.aria_disabled(true).opacity(0.4)
    } else {
        refresh.on_press(|app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.refresh_usage(now);
            }
            app.refresh_all_limits(now);
        })
    };
    let close = tool(look, "close-usage", &icons::CLOSE, "Close usage")
        .help("Close (Esc)")
        .press_on_return()
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.leave_usage();
            }
        });
    let crumbs = row()
        .key("usage-crumbs")
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .min_w(0.0)
        .child(text("Usage").role("heading").font(TITLE).color(look.text))
        .child(text("/").font(SMALL).color(look.faint))
        .child(crate::usage_many_view::filter(look, main, together, layer))
        .child(text("/").font(SMALL).color(look.faint))
        .child(filter(look, main, layer));
    let tools = row()
        .key("usage-tools")
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap(8.0)
        .child(period)
        .child(refresh);
    // The same tree at both widths: a control keeps its place when the window is dragged.
    let left = col().key("usage-left").min_w(0.0).child(crumbs);
    let said = if width >= ONE_LINE {
        row().items_center().child(left.grow(1.0)).child(tools)
    } else {
        col().child(left).child(tools)
    };
    row()
        .key("usage-bar")
        .min_h(52.0)
        .w_full()
        .pr(12.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .window_drag()
        .child(said.key("usage-head").grow(1.0).min_w(0.0).gap(8.0))
        .child(close)
}

const METRICS: [(Metric, &str); 2] = [(Metric::Cost, "Cost"), (Metric::Tokens, "Tokens")];

fn show_days(days: u16) -> impl Fn(&mut App) + 'static {
    move |app| {
        let now = app.time();
        if let Some(main) = app.main_mut() {
            main.show_usage_days(days, now);
        }
    }
}

fn show_metric(metric: Metric) -> impl Fn(&mut App) + 'static {
    move |app| {
        if let Some(main) = app.main_mut() {
            main.show_usage_metric(metric);
        }
    }
}

fn period_segments(look: &Look, main: &Main) -> El {
    let periods = PERIODS
        .iter()
        .map(|&(days, words)| {
            segment(
                look,
                format!("usage-days-{days}"),
                words,
                main.usage.days() == days,
            )
            .on_press(show_days(days))
        })
        .collect();
    segments(look, "Usage period", periods)
}

fn metric_segments(look: &Look, main: &Main) -> El {
    let metrics = METRICS
        .into_iter()
        .map(|(metric, words)| {
            segment(
                look,
                format!("usage-{}", words.to_lowercase()),
                words,
                main.usage.metric == metric,
            )
            .on_press(show_metric(metric))
        })
        .collect();
    segments(look, "Usage metric", metrics)
}

fn period_select(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let days = main.usage.days();
    let said = PERIODS
        .iter()
        .find(|one| one.0 == days)
        .map_or("Period", |one| one.1);
    let trigger = row()
        .key("usage-period-trigger")
        .h(28.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .radius(7.0)
        .role("button")
        .focusable(true)
        .label(format!("Usage period: {said}"))
        .hover_fill(look.hover)
        .child(text(said).font(SMALL).color(look.text))
        .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.faint));
    let mut menu = Menu::new("usage-period-menu")
        .label("Usage period")
        .trigger(trigger)
        .open(main.usage.picking())
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                let open = !main.usage.picking();
                main.pick_usage_period(open);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_usage_period(false);
            }
        });
    for &(one, words) in PERIODS.iter() {
        menu = menu.item(
            MenuItem::new(words)
                .key(format!("usage-days-{one}"))
                .checked(one == days)
                .on_select(show_days(one)),
        );
    }
    menu.build(&look.kit, layer)
}

/// An empty page's or an error's words, in the middle.
fn notice(look: &Look, title: &str, words: &str, button: Option<El>) -> El {
    col()
        .key("usage-notice")
        .role("status")
        .w_full()
        .py(48.0)
        .gap(8.0)
        .items_center()
        .child(text(title).font(TITLE).color(look.text))
        .child(
            text(words)
                .font(SMALL)
                .color(look.muted)
                .wrap()
                .max_w(380.0),
        )
        .children(button)
}

fn skeleton(look: &Look) -> El {
    let block = |width: f32, height: f32| el().w(width).h(height).radius(6.0).fill(look.hover);
    col()
        .key("usage-loading")
        .role("status")
        .label("Loading usage")
        .gap(20.0)
        .child(
            row()
                .gap(24.0)
                .child(
                    col()
                        .w(288.0)
                        .gap(16.0)
                        .child(block(160.0, 40.0))
                        .child(block(288.0, 36.0))
                        .child(block(288.0, 36.0)),
                )
                .child(el().grow(1.0).h(260.0).radius(8.0).fill(look.hover)),
        )
        .child(el().w_full().h(56.0).radius(8.0).fill(look.hover))
        .child(el().w_full().h(160.0).radius(8.0).fill(look.hover))
}

fn body(
    app: &App,
    look: &Look,
    main: &Main,
    together: &Together,
    width: f32,
    wide: bool,
    layer: &mut Vec<El>,
) -> Vec<El> {
    let asks = app.usage_asks_together();
    if !asks.is_empty() {
        return vec![access(app, look, &asks)];
    }
    if together.machines.iter().all(|one| !one.2) {
        let words = "Select an environment to see its limits and its usage.";
        return vec![notice(look, "No environment selected", words, None)];
    }
    let limits = usage_limits_view::body(app, look, main, width, wide, layer);
    let limits = limits.unwrap_or_else(|| {
        vec![
            text("Loading limits…")
                .key("usage-limits-loading")
                .role("status")
                .font(SMALL)
                .color(look.muted),
        ]
    });
    vec![
        part(look, LIMITS, "Limits", None, limits),
        part(
            look,
            SPEND,
            "Spend",
            Some(
                row()
                    .key("usage-spend-aside")
                    .gap(12.0)
                    .items_center()
                    .children(refreshing(look, together.totals.as_ref()))
                    .child(metric_segments(look, main)),
            ),
            spend(look, main, together, wide),
        ),
    ]
}

/// One of the two parts of the page, under its name.
fn part(look: &Look, key: &str, name: &str, aside: Option<El>, shown: Vec<El>) -> El {
    let head = row()
        .min_h(28.0)
        .gap(12.0)
        .items_center()
        .child(text(name).role("heading").font(TITLE).color(look.text))
        .child(el().grow(1.0))
        .children(aside);
    col()
        .key(key)
        .role("group")
        .label(name)
        .gap(16.0)
        .child(head)
        .children(shown)
}

/// Says that the figures are older while new ones are read, where it moves nothing.
fn refreshing(look: &Look, totals: Option<&Totals>) -> Option<El> {
    let shown = totals.is_some_and(|totals| totals.stale && totals.reading);
    shown.then(|| {
        text("Refreshing…")
            .key("usage-refreshing")
            .role("status")
            .font(SMALL)
            .color(look.muted)
    })
}

/// Older figures, as the web app marks them (`figureClass`).
pub(crate) fn older(part: El, totals: &Totals) -> El {
    if totals.stale {
        part.opacity(0.4)
    } else {
        part
    }
}

/// What the sessions of the chosen period came to.
fn spend(look: &Look, main: &Main, together: &Together, wide: bool) -> Vec<El> {
    let retry = || {
        button(look, "usage-retry", "Retry").on_press(|app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.load_usage(now);
            }
        })
    };
    let failed = together.totals.is_none()
        && !together.missing.is_empty()
        && (together.machines.iter())
            .filter(|one| one.2)
            .all(|one| one.3 == Status::Unavailable);
    if failed {
        let words = together.missing.join(" ");
        return vec![notice(look, "Could not read usage", &words, Some(retry()))];
    }
    // What is left out is said above the sums, so that they are not taken for all of them.
    let lines: Vec<El> = (together.missing.iter().chain(&together.notes))
        .enumerate()
        .map(|(at, words)| {
            text(words.as_str())
                .key(format!("usage-left-out-{at}"))
                .role("status")
                .font(SMALL)
                .color(look.muted)
                .wrap()
        })
        .collect();
    let Some(totals) = &together.totals else {
        if together
            .machines
            .iter()
            .any(|one| one.2 && one.3 == Status::Scanning)
        {
            return vec![skeleton(look)];
        }
        let words = together.missing.join(" ");
        return vec![notice(look, "Could not read usage", &words, Some(retry()))];
    };
    let usage = &totals.usage;
    let with_lines = |parts: Vec<El>| lines.into_iter().chain(parts).collect();
    if let Some(direction) = usage.mismatch {
        let words = together
            .notes
            .first()
            .cloned()
            .unwrap_or_else(|| direction.to_owned());
        return vec![notice(look, "Usage unavailable", &words, None)];
    }
    if usage.sessions == 0.0 && usage.messages.is_empty() {
        // A kept empty answer says nothing about the newly asked period.
        if totals.window.days != main.usage.days() {
            return vec![skeleton(look)];
        }
        let title = match totals.window.days {
            1 => "No usage in the past 24 hours".to_owned(),
            days => format!("No usage in the past {days} days"),
        };
        let words = "Sessions from your providers show up here once they run. Pick a longer period to look further back.";
        return with_lines(vec![notice(look, &title, words, None)]);
    }
    with_lines(
        overview(look, main, totals, wide)
            .into_iter()
            .map(|part| older(part, totals))
            .collect(),
    )
}

/// The question whether the agents' files may be read (`UsageAccessQuestion`).
fn access(app: &App, look: &Look, asks: &[(Machine<'_>, usage::Ask)]) -> El {
    let saving = (asks.iter()).any(|(one, _)| one.main.is_some_and(|main| main.usage.saving()));
    let several = app.usage_machines().len() > 1;
    let mut asking: Vec<&str> = asks.iter().map(|(one, _)| one.id.as_str()).collect();
    asking.dedup();
    let declined = |one: &Machine<'_>, instance: &str| {
        one.main.is_some_and(|main| main.usage.declined(instance))
    };
    let line = |machine: &Machine<'_>, ask: &usage::Ask| {
        let on = !declined(machine, &ask.instance);
        let instance = ask.instance.clone();
        let of = machine.id.clone();
        let name = if several {
            format!("{} on {}", ask.name, machine.label)
        } else {
            ask.name.clone()
        };
        let sign = if ask.driver == "claudeAgent" {
            mark(look, Provider::Claude, 18.0)
        } else {
            agent_sign::logo(look, &ask.driver, 18.0)
        };
        let switch = settings_page::switch(look, on)
            .key(format!("usage-allow-{}", ask.instance))
            .label(name.as_str());
        let switch = if saving {
            switch.aria_disabled(true).opacity(0.5)
        } else {
            switch.on_press(move |app: &mut App| {
                app.toggle_usage_ask_of(&of, &instance);
            })
        };
        row()
            .key(if machine.shown {
                format!("usage-ask:{}", ask.instance)
            } else {
                format!("usage-ask:{}:{}", machine.id, ask.instance)
            })
            .px(16.0)
            .py(14.0)
            .gap(14.0)
            .items_center()
            .child(
                el().size(32.0, 32.0)
                    .radius(8.0)
                    .border(1.0, look.line)
                    .fill(look.raised)
                    .center()
                    .child(sign),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(ask.name.as_str())
                            .font(SMALL_MEDIUM)
                            .color(look.text)
                            .wrap(),
                    )
                    .child(text(ask.reads()).font(TINY).color(look.muted).wrap()),
            )
            .child(switch)
    };
    // A block for each machine, which names it where the page is about several.
    let blocks = asking.iter().map(|&id| {
        let of = || asks.iter().filter(|(one, _)| one.id == id);
        let named = of().next().filter(|_| several).map(|(one, _)| {
            text(one.label.as_str())
                .role("heading")
                .font(SMALL_MEDIUM)
                .color(look.muted)
                .wrap()
        });
        col()
            .key(format!("usage-asks:{id}"))
            .gap(8.0)
            .children(named)
            .child(
                col()
                    .radius(values::ROW_CARD)
                    .border(1.0, look.line)
                    .fill(look.raised)
                    .children(of().map(|(machine, ask)| line(machine, ask))),
            )
    });
    let none = (asks.iter()).all(|(one, ask)| declined(one, &ask.instance));
    // A press answers for what stands on the screen, not for what has come since.
    let drawn: Vec<(String, String)> = (asks.iter())
        .map(|(one, ask)| (one.id.clone(), ask.instance.clone()))
        .collect();
    let answer = |one: El, allow: bool, off: bool| {
        if off {
            one.aria_disabled(true).opacity(0.5)
        } else {
            let drawn = drawn.clone();
            one.on_press(move |app: &mut App| {
                let now = app.time();
                app.answer_usage_asks_of(allow, &drawn, now);
            })
        }
    };
    let mut said: Vec<(String, String)> = (asks.iter())
        .filter_map(|(one, _)| {
            let words = one.main?.usage.save_problem()?;
            let words = if several {
                format!("{}: {words}", one.label)
            } else {
                words.to_owned()
            };
            Some((one.id.clone(), words))
        })
        .collect();
    said.dedup();
    let problem = said.iter().enumerate().map(|(at, (_, words))| {
        col()
            .key(if at == 0 {
                "usage-access-problem".to_owned()
            } else {
                format!("usage-access-problem-{at}")
            })
            .role("alert")
            .label(words.as_str())
            .child(text(words.as_str()).font(SMALL).color(look.failed).wrap())
    });
    col()
        .key("usage-question")
        .w_full()
        .py(48.0)
        .items_center()
        .child(
            col()
                .key("usage-access")
                .w_full()
                .max_w(384.0)
                .gap(20.0)
                .child(
                    col()
                        .gap(4.0)
                        .child(
                            text("Show agent usage?")
                                .role("heading")
                                .font(ASKS)
                                .color(look.title),
                        )
                        .child(
                            text("talia reads these from each agent, system-wide. Pick which agents to allow.")
                                .font(SMALL)
                                .color(look.muted)
                                .wrap(),
                        ),
                )
                .children(blocks)
                .children(problem)
                .child(
                    row()
                        // A button held while the list changes is not the one released.
                        .key(format!(
                            "usage-answers-{}",
                            (drawn.iter())
                                .map(|one| one.1.as_str())
                                .collect::<Vec<_>>()
                                .join("+")
                        ))
                        .gap(8.0)
                        .justify_end()
                        .child(answer(
                            button(look, "usage-deny", "Don't allow"),
                            false,
                            saving,
                        ))
                        .child(answer(
                            primary(look, "usage-grant", "Allow"),
                            true,
                            saving || none,
                        )),
                ),
        )
}

/// "Usage access" on a login's card in the settings (`ProviderInstanceCard`): the way to change
/// what was answered to the question. None for an agent whose usage is not read.
pub(crate) fn access_setting(
    look: &Look,
    main: &Main,
    instance: &str,
    driver: &str,
    name: &str,
) -> Option<El> {
    let reads = usage::access_reads(driver)?;
    let on = usage::access_allowed(main.server_config().value(), instance);
    let switch = settings_page::switch(look, on)
        // The login in the key: what is held for one is never released on another.
        .key(format!("provider-usage-access-{instance}"))
        .label(format!("Usage access for {name}"));
    let switch = if main.usage.saving() || !main.server_config().loaded() {
        switch.aria_disabled(true).opacity(0.5)
    } else {
        let (instance, driver) = (instance.to_owned(), driver.to_owned());
        switch.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_usage_access(&instance, &driver, !on);
            }
        })
    };
    let email = usage::login_email(main.server_config().value(), instance).map(|email| {
        let shown = main.usage.email_shown(instance);
        let (said, label) = if shown {
            (
                format!("Authenticated as {email}"),
                "Hide the account email",
            )
        } else {
            (
                "Authenticated as ••••••".to_owned(),
                "Show the account email",
            )
        };
        let instance = instance.to_owned();
        row()
            .key(format!("provider-usage-email-{instance}"))
            .role("button")
            .focusable(true)
            .label(label)
            .child(text(said).font(SMALL).color(look.muted))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_login_email(&instance);
                }
            })
    });
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .child(text("Usage access").font(TITLE).color(look.text))
        .child(text(reads).font(SMALL.lh(18.0)).color(look.muted).wrap());
    let problem = main.usage.card_problem(instance).map(|words| {
        col()
            .key("provider-usage-access-problem")
            .role("alert")
            .label(words)
            .child(text(words).font(SMALL).color(look.failed).wrap())
    });
    Some(
        col()
            .px(16.0)
            .py(14.0)
            .gap(6.0)
            .children(email)
            // By key: the account's address appears above it.
            .child(
                row()
                    .key("provider-usage-access")
                    .gap(14.0)
                    .items_center()
                    .child(words)
                    .child(switch),
            )
            .children(problem),
    )
}

/// The providers with something to show, in their fixed order.
fn active(usage: &Usage) -> Vec<Provider> {
    Provider::ALL
        .into_iter()
        .filter(|&provider| {
            usage
                .providers
                .iter()
                .any(|one| one.provider == provider && (one.tokens > 0.0 || one.cost > 0.0))
        })
        .collect()
}

pub(crate) fn mark(look: &Look, provider: Provider, size: f32) -> El {
    let sign = agent_sign::logo(look, provider.driver(), size);
    if provider == Provider::Claude {
        // The colour of the brand, on the charts and beside them.
        sign.color(hex("#d97757").unwrap_or(look.claude))
    } else {
        sign
    }
}

fn sessions(count: f64) -> String {
    let word = if (count - 1.0).abs() < 0.5 {
        "session"
    } else {
        "sessions"
    };
    format!("{} {word}", usage::count(count))
}

fn overview(look: &Look, main: &Main, shown: &Totals, wide: bool) -> Vec<El> {
    let data = &shown.usage;
    let metric = main.usage.metric;
    let providers = active(data);
    let hourly = shown.window.hours.is_some();

    let figure = written(
        metric,
        match metric {
            Metric::Cost => data.cost,
            Metric::Tokens => data.tokens.total(),
        },
    );
    let unpriced = (metric == Metric::Cost && data.unpriced_share() > 0.0).then(|| {
        let words = format!(
            "API estimate excludes {} unpriced records.",
            usage::percent(data.unpriced_share())
        );
        el().key("usage-unpriced")
            .role("img")
            .label(words.clone())
            .help(words)
            .child(icon(&icons::INFO, 12.0).color(look.muted))
    });
    let head = col()
        .gap(4.0)
        .child(
            text(figure.clone())
                .key("usage-figure")
                .role("status")
                .label(figure)
                .font(FIGURE)
                .color(look.title),
        )
        .child(
            row()
                .gap(4.0)
                .items_center()
                .child(text(sessions(data.sessions)).font(TINY).color(look.muted))
                .children(unpriced),
        );

    let value = |provider: Provider| {
        let one = data.providers.iter().find(|one| one.provider == provider);
        one.map_or((0.0, 0.0, 0.0), |one| match metric {
            Metric::Cost => (one.cost, one.cost_share, one.sessions),
            Metric::Tokens => (one.tokens, one.token_share, one.sessions),
        })
    };
    let mut ranked = providers.clone();
    ranked.sort_by(|&a, &b| value(b).0.total_cmp(&value(a).0));
    let of = match metric {
        Metric::Cost => "of cost",
        Metric::Tokens => "of tokens",
    };
    let by_provider = ranked.iter().map(|&provider| {
        let (amount, share, count) = value(provider);
        let share = format!("{} {of}", usage::percent(share));
        col()
            .key(format!("usage-provider-{}", provider.key()))
            .role("group")
            .label(format!(
                "{}: {}, {share}, {}",
                provider.label(),
                written(metric, amount),
                sessions(count)
            ))
            .gap(4.0)
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(el().size(8.0, 8.0).radius(4.0).fill(color(look, provider)))
                    .child(mark(look, provider, 16.0))
                    .child(text(provider.label()).font(SMALL).color(look.text))
                    .child(text(sessions(count)).font(TINY).color(look.muted))
                    .child(el().grow(1.0))
                    .child(
                        text(written(metric, amount))
                            .font(SMALL_MEDIUM)
                            .color(look.text),
                    ),
            )
            .child(text(share).font(TINY).color(look.muted))
    });
    let left = col().gap(20.0).child(head).children(by_provider);
    let heading = match (hourly, metric) {
        (true, Metric::Tokens) => "Hourly processed tokens",
        (true, Metric::Cost) => "Hourly cost",
        (false, Metric::Tokens) => "Daily processed tokens",
        (false, Metric::Cost) => "Daily cost",
    };
    let right = col()
        .gap(12.0)
        .child(
            col()
                .gap(4.0)
                .child(text(heading).role("heading").font(TITLE).color(look.text))
                .child(text(shown.window.label(true)).font(TITLE).color(look.text)),
        )
        .child(chart(
            look,
            ChartOf::Page,
            &shown.window,
            data,
            &providers,
            metric,
            { main.usage.hovered }.map(|at| (at, main.usage.pointer)),
        ));
    let top = if wide {
        row()
            .gap(24.0)
            .items_start()
            .child(left.w(288.0))
            .child(right.grow(1.0).min_w(0.0))
    } else {
        col().gap(24.0).child(left).child(right)
    };

    let messages = data.messages.iter().enumerate().map(|(at, words)| {
        text(words.as_str())
            .key(format!("usage-message-{at}"))
            .font(SMALL)
            .color(look.muted)
            .wrap()
    });
    let mut parts: Vec<El> = messages.collect();
    // Each is named: what comes after a part that is only sometimes there would else be made anew.
    parts.push(top.key("usage-top"));
    parts.push(totals(look, data, wide).key("usage-totals"));
    if data.tokens.total() > 0.0 {
        parts.push(shares(look, data, metric, wide).key("usage-shares"));
    }
    parts.push(breakdown(look, main, shown, &providers).key("usage-breakdown"));
    parts
}

fn totals(look: &Look, data: &Usage, wide: bool) -> El {
    let one = |label: &str, value: String| {
        let column = col()
            .role("group")
            .label(format!("{label}: {value}"))
            .grow(1.0)
            .gap(2.0);
        let column = if wide {
            column.w(0.0).min_w(0.0)
        } else {
            column.min_w(140.0)
        };
        column
            .child(text(label).font(TINY).color(look.muted))
            .child(text(value).font(BIG).color(look.text))
    };
    col()
        .gap(8.0)
        .child(
            text("Totals")
                .role("heading")
                .font(SMALL_MEDIUM)
                .color(look.text),
        )
        .child(
            row()
                .flex_wrap()
                .gap(24.0)
                .child(one("Processed tokens", usage::tokens(data.tokens.total())))
                .child(one("Cached input", usage::tokens(data.tokens.cached_input)))
                .child(one(
                    "Uncached input",
                    usage::tokens(data.tokens.uncached_input),
                ))
                .child(one("Output", usage::tokens(data.tokens.output)))
                .child(one("Cache savings", data.cache_savings_words())),
        )
}

/// A bar cut into parts, and what each part is (`UsageShareBar`).
#[expect(clippy::cast_possible_truncation, reason = "a share of a width")]
pub(crate) fn share_bar(
    look: &Look,
    name: &str,
    parts: &[Segment],
    metric: Metric,
    aside: Option<El>,
) -> Option<El> {
    let total: f64 = parts.iter().map(|part| part.value).sum();
    if total <= 0.0 {
        return None;
    }
    let ink = |part: &Segment| look.title.alpha(f32::from(part.ink) / 100.0);
    let bar = row()
        .w_full()
        .h(8.0)
        .gap(2.0)
        .children(parts.iter().map(|part| {
            el().grow((part.value / total) as f32)
                .min_w(4.0)
                .h_full()
                .radius(2.0)
                .fill(ink(part))
                .help(format!(
                    "{}\n{}\n{}",
                    part.label,
                    written(metric, part.value),
                    usage::percent(part.value / total)
                ))
        }));
    let legend = row()
        .flex_wrap()
        .gap(16.0)
        .children(parts.iter().map(|part| {
            let value = written(metric, part.value);
            row()
                .role("listitem")
                .label(format!(
                    "{} {value}, {}",
                    part.label,
                    usage::percent(part.value / total)
                ))
                .gap(6.0)
                .items_center()
                .child(el().size(8.0, 8.0).radius(2.0).fill(ink(part)))
                .child(text(part.label).font(TINY).color(look.muted))
                .child(text(value).font(TINY).color(look.text))
        }));
    Some(
        col()
            .grow(1.0)
            .min_w(280.0)
            .gap(10.0)
            .child(
                row()
                    .gap(12.0)
                    .justify_between()
                    .child(
                        text(name)
                            .role("heading")
                            .font(TINY_MEDIUM)
                            .color(look.text),
                    )
                    .children(aside),
            )
            .child(bar)
            .child(legend),
    )
}

fn shares(look: &Look, data: &Usage, metric: Metric, wide: bool) -> El {
    let bars: Vec<El> = match metric {
        Metric::Tokens => share_bar(look, "Tokens by type", &data.token_types(), metric, None)
            .into_iter()
            .collect(),
        Metric::Cost => {
            let premium = (data.speed_premium >= 0.005).then(|| {
                text(format!("+{} for speed", usage::usd(data.speed_premium)))
                    .font(TINY)
                    .color(look.muted)
            });
            [
                share_bar(look, "Cost by type", &data.cost_types(), metric, None),
                share_bar(look, "Cost by speed", &data.speeds(), metric, premium),
            ]
            .into_iter()
            .flatten()
            .collect()
        }
    };
    let alone = wide && bars.len() == 1;
    let parts = if wide { row() } else { col() };
    parts
        .gap(48.0)
        .items_start()
        .children(bars)
        .children(alone.then(|| el().grow(1.0).min_w(280.0)))
}

/// A cell at the right of its column.
fn end(width: f32, cell: El) -> El {
    row().w(width).justify_end().child(cell)
}

fn model_row(look: &Look, model: &Model, metric: Metric, peak: f64) -> El {
    let value = match metric {
        Metric::Cost => model.cost,
        Metric::Tokens => model.tokens.total(),
    };
    let share = match metric {
        Metric::Tokens => usage::percent(model.token_share),
        Metric::Cost if model.cost_unknown() => "-".to_owned(),
        Metric::Cost => usage::percent(model.cost_share),
    };
    let cost = if model.cost_unknown() {
        "Unpriced".to_owned()
    } else {
        usage::usd(model.cost)
    };
    let tokens = usage::tokens(model.tokens.total());
    #[expect(clippy::cast_possible_truncation, reason = "a width in points")]
    let bar = (value > 0.0 && peak > 0.0).then(|| {
        let width = ((value / peak) as f32 * 192.0).max(8.0);
        el().w(width)
            .h(2.0)
            .radius(1.0)
            .fill(color(look, model.provider))
    });
    let (provider, name) = (model.provider, model.name.clone());
    // The whole row opens the model's details.
    row()
        .key(format!("usage-model-row-{}-{}", provider.key(), model.name))
        .role("button")
        .focusable(true)
        .label(format!("{}: {cost}, {share}, {tokens} tokens", model.name))
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_usage_model(provider, &name);
            }
        })
        .min_h(34.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line.alpha(0.6))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(5.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(mark(look, model.provider, 14.0))
                        .child(
                            text(model.name.as_str())
                                .font(SMALL)
                                .color(look.text)
                                .truncate(),
                        ),
                )
                .children(bar),
        )
        .child(end(
            COLUMN,
            text(cost).font(SMALL).color(if model.cost_unknown() {
                look.muted
            } else {
                look.text
            }),
        ))
        .child(end(COLUMN, text(share).font(SMALL).color(look.muted)))
        .child(end(COLUMN, text(tokens).font(SMALL).color(look.muted)))
}

fn head_row(look: &Look, cells: Vec<El>) -> El {
    row()
        .h(28.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .children(cells)
}

fn heading(look: &Look, words: &str) -> El {
    text(words).font(TINY).color(look.muted)
}

fn empty(look: &Look) -> El {
    row().py(24.0).center().child(
        text("No activity in this window.")
            .font(SMALL)
            .color(look.muted),
    )
}

fn by_model(look: &Look, data: &Usage, metric: Metric) -> El {
    let mut models: Vec<&Model> = data.models.iter().collect();
    let value = |model: &Model| match metric {
        Metric::Cost => model.cost,
        Metric::Tokens => model.tokens.total(),
    };
    if metric == Metric::Tokens {
        models.sort_by(|a, b| {
            { value(b).total_cmp(&value(a)) }.then_with(|| b.cost.total_cmp(&a.cost))
        });
    }
    let peak = models.iter().map(|one| value(one)).fold(0.0, f64::max);
    let head = head_row(
        look,
        vec![
            row().grow(1.0).child(heading(look, "Model")),
            end(COLUMN, heading(look, "Cost")),
            end(COLUMN, heading(look, "Share")),
            end(COLUMN, heading(look, "Tokens")),
        ],
    );
    col()
        .key("usage-models")
        .role("table")
        .label("Usage by model")
        .child(head)
        .children(models.is_empty().then(|| empty(look)))
        .children(
            models
                .into_iter()
                .map(|model| model_row(look, model, metric, peak)),
        )
}

/// Days or hours, the newest first.
fn by_time(look: &Look, shown: &Totals, providers: &[Provider]) -> El {
    let hourly = shown.window.hours.is_some();
    let zone = shown.window.zone();
    let periods = shown.window.periods();
    let hours: Vec<i64> = periods
        .iter()
        .filter_map(|period| match period {
            Period::Hour(at) => Some(*at),
            Period::Day(_) => None,
        })
        .collect();
    // The window of a day that begins and ends at the same hour of the clock dates those two.
    let collide = match (hours.first(), hours.last()) {
        (Some(&first), Some(&last)) if first != last => {
            let label = |at| usage::hour_short(at, &zone, talia_native_client::time::hour12());
            (label(first) == label(last)).then_some([first, last])
        }
        _ => None,
    };
    let name = |period: &Period| match period {
        Period::Day(day) => usage::day_short(day),
        Period::Hour(at) if collide.is_some_and(|ends| ends.contains(at)) => {
            usage::date_time_short(*at, &zone, talia_native_client::time::hour12())
        }
        Period::Hour(at) => usage::hour_short(*at, &zone, talia_native_client::time::hour12()),
    };
    let first = if hourly { "Hour" } else { "Day" };
    let cell = |words: String, ink: Color| end(100.0, text(words).font(SMALL).color(ink));
    let mut head = vec![row().grow(1.0).child(heading(look, first))];
    head.extend(
        providers
            .iter()
            .map(|one| end(100.0, heading(look, one.label()))),
    );
    head.push(end(100.0, heading(look, "Total")));
    head.push(end(100.0, heading(look, "Tokens")));
    let rows = shown.usage.periods.iter().rev().map(|totals| {
        let words = name(&totals.period);
        row()
            .role("row")
            .label(format!(
                "{words}: {}, {} tokens",
                usage::usd(totals.all.cost),
                usage::tokens(totals.all.tokens)
            ))
            .h(34.0)
            .items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line.alpha(0.6))
            .child(
                row()
                    .grow(1.0)
                    .child(text(words).font(SMALL).color(look.text)),
            )
            .children(providers.iter().map(|provider| {
                let cost = totals.by_provider.get(provider).map_or(0.0, |one| one.cost);
                cell(usage::usd(cost), look.muted)
            }))
            .child(cell(usage::usd(totals.all.cost), look.text))
            .child(cell(usage::tokens(totals.all.tokens), look.muted))
    });
    col()
        .key("usage-times")
        .role("table")
        .label("Usage breakdown by time")
        .child(head_row(look, head))
        .children(shown.usage.periods.is_empty().then(|| empty(look)))
        .children(rows)
}

fn breakdown(look: &Look, main: &Main, shown: &Totals, providers: &[Provider]) -> El {
    let time = if shown.window.hours.is_some() {
        "Hour"
    } else {
        "Day"
    };
    let choices = [(Breakdown::Model, "Model"), (Breakdown::Time, time)]
        .into_iter()
        .map(|(which, words)| {
            let key = match which {
                Breakdown::Model => "usage-by-model",
                Breakdown::Time => "usage-by-time",
            };
            segment(look, key.to_owned(), words, main.usage.breakdown == which).on_press(
                move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.usage.breakdown = which;
                    }
                },
            )
        })
        .collect();
    let table = match main.usage.breakdown {
        Breakdown::Model => by_model(look, &shown.usage, main.usage.metric),
        Breakdown::Time => by_time(look, shown, providers),
    };
    col()
        .gap(8.0)
        .child(
            row()
                .min_h(28.0)
                .items_center()
                .justify_between()
                .child(
                    text("Breakdown")
                        .role("heading")
                        .font(SMALL_MEDIUM)
                        .color(look.text),
                )
                .child(segments(look, "Usage breakdown", choices)),
        )
        .child(table)
}
