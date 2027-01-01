//! The limits of the thread's provider, account by account: in the pill over the message field after
//! `/usage-limits` (`ComposerUsageLimits.tsx`).

use rune::{El, Tx, col, el, hex, icon, row, text};
use talia_native_client::limits::{self, Window};
use talia_native_client::time::Millis;
use talia_native_client::usage::pools::Choice;
use talia_native_client::usage::pools::panel::{Account, Report};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::{App, Main};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::notices_over_view::Said;
use crate::pane_view::way_back;
use crate::pill_view::once_still;
use crate::sign_in_view::redacted;
use crate::usage_limits_view::{layer, manage, pace_icon, pace_words, provider, share};
use crate::{icons, usage_chart};

/// Under this much left the panel warns.
const LOW: u8 = 25;
const BAR: f32 = 12.0;
const TRACK: f32 = 6.0;
/// The column of the pace and the time until the reset.
const RESETS: f32 = 124.0;

/// The accounts, whose keys are told from those of another pane.
struct Shown<'a> {
    look: &'a Look,
    main: &'a Main,
    named: String,
    now: Millis,
}

impl<'a> Shown<'a> {
    fn new(look: &'a Look, main: &'a Main, now: Millis) -> Self {
        let named = way_back(main, "limits-panel");
        Self {
            look,
            main,
            named,
            now,
        }
    }

    fn small(&self, words: impl Into<String>) -> El {
        text(words.into())
            .font(TINY)
            .color(self.look.muted)
            .wrap()
            .min_w(0.0)
    }

    /// What the account is called, an address only once it is asked for, its provider and plan.
    fn who(&self, at: &str, one: &Account) -> El {
        let look = self.look;
        let name = |words: &str| text(words).font(TINY_MEDIUM).color(look.text).wrap();
        let label = if one.private {
            let shown = self.main.limits_address_shown(&one.id);
            let (face, help) = if shown {
                (one.label.as_str(), "Click to hide account")
            } else {
                ("••••••", "Click to reveal account")
            };
            let id = one.id.clone();
            let label = "Toggle account label visibility".to_owned();
            let key = format!("{}:address:{at}", self.named);
            redacted(&key, label, help, name(face), move |main| {
                main.toggle_limits_address(&id);
            })
        } else {
            name(&one.label)
        };
        row()
            .gap(8.0)
            .items_center()
            .flex_wrap()
            .min_w(0.0)
            .child(label)
            .children(one.plan.as_deref().map(|words| self.small(words)))
    }

    fn window(&self, one: &Account, window: &Window) -> El {
        let look = self.look;
        let ink = { one.accent.as_deref().and_then(hex) }.unwrap_or_else(|| {
            provider(&one.driver).map_or(look.title, |one| usage_chart::color(look, one))
        });
        let left = limits::left(window);
        let filled = f64::from(limits::share_shown(left));
        let time = limits::time_left(window, self.now);
        let resets = limits::resets_in(window, self.now).filter(|_| !window.passed);
        let words = if window.passed {
            limits::after_reset(window.checks).to_owned()
        } else {
            limits::share_words(left)
        };
        let elapsed = time.map(|time| format!("{time}% of the window left"));
        let spoken = [Some(words.clone()), elapsed.clone(), resets.clone()];
        let spoken: Vec<String> = spoken.into_iter().flatten().collect();
        let spoken = format!("{}: {}", window.label, spoken.join(", "));
        let mut help = vec![words.clone()];
        if let Some(elapsed) = elapsed {
            help.push(elapsed);
            help.push("The line is where even spending would be.".to_owned());
        }
        help.extend(limits::pace(window, self.now).map(|pace| pace_words(pace).to_owned()));
        help.extend({ window.resets_at }.map(|at| {
            let word = if window.passed { "Reset" } else { "Resets" };
            format!("{word} {}", limits::clock_time(at, self.now))
        }));
        help.extend(resets.clone());
        let when = resets;
        let tick = time.map(|time| {
            let at = f64::from(limits::share_shown(time).clamp(2, 98));
            layer()
                .items_center()
                .child(share(at))
                .child(el().w(2.0).h(BAR).radius(1.0).fill(look.title))
                .child(share(100.0 - at))
        });
        let bar = el()
            .role("img")
            .focusable(true)
            .label(spoken)
            .help(help.join("\n"))
            .h(BAR)
            .grow(1.0)
            .flex_basis(0.0)
            .min_w(48.0)
            .child(
                layer().items_center().child(
                    row()
                        .w_full()
                        .h(TRACK)
                        .clip_rounded(TRACK / 2.0)
                        .fill(look.hover)
                        .child(share(filled).radius(TRACK / 2.0).fill(ink))
                        .child(share(100.0 - filled)),
                ),
            )
            .children(tick);
        // `Weekly · Opus`: the period, and what it is the limit of.
        let mut parts = window.label.split('·').map(str::trim);
        let period = parts.next().unwrap_or_default();
        let label = row()
            .grow(1.0)
            .flex_basis(0.0)
            .min_w(0.0)
            .gap(8.0)
            .flex_wrap()
            .child(self.small(period))
            .children(parts.map(|model| text(model).font(TINY).color(look.text).wrap()));
        let pace = limits::pace(window, self.now).map(|pace| pace_icon(look, pace));
        row()
            .min_h(20.0)
            .gap(12.0)
            .items_center()
            .child(label)
            .child(text(words).font(TINY_MEDIUM).color(look.text))
            .child(bar)
            .child(
                row()
                    .w(RESETS)
                    .gap(6.0)
                    .items_center()
                    .children(pace)
                    .child(el().grow(1.0))
                    .children(when.map(|when| text(when).font(TINY).color(look.muted))),
            )
    }

    /// A banked credit is used on the page of the limits, which asks first.
    fn credit(&self, at: &str, index: usize, one: &Choice) -> El {
        let input = one.input.clone();
        row()
            .gap(12.0)
            .items_center()
            .child(self.small(one.summary.as_str()).grow(1.0))
            .child(
                Button::new(one.action)
                    .variant(Variant::Outline)
                    .size(Size::Xs)
                    .build(self.look.paint())
                    .on_press(once_still(move |app: &mut App, _| {
                        crate::limits::open_limits(app);
                        app.wish_credit(input.clone());
                    }))
                    .key(format!("{}:credit:{at}:{index}", self.named)),
            )
    }

    fn account(&self, at: &str, one: &Account) -> El {
        let look = self.look;
        let source = one.source.as_deref().map(|source| {
            // A hub names an account after its file, which may hold the address.
            let hidden = one.id.contains('@') && !self.main.limits_address_shown(&one.id);
            let id = if hidden {
                "••••••"
            } else {
                &one.id
            };
            el().size(20.0, 20.0)
                .center()
                .role("img")
                .focusable(true)
                .label("Account source and ID")
                .help(format!("Source: {source}\nAccount ID: {id}"))
                .child(icon(&icons::INFO, 12.0).color(look.muted))
        });
        let windows = if let Some(notice) = &one.notice {
            vec![self.small(notice.as_str())]
        } else {
            let windows = one.windows.iter().map(|window| self.window(one, window));
            windows.collect()
        };
        let link = one.manage.as_deref().map(|url| {
            row().child(manage(look, format!("{}:manage:{at}", self.named), url).ml(-8.0))
        });
        let credits = one.credits.iter().enumerate();
        col()
            .key(format!("{}:account:{at}", self.named))
            .gap(4.0)
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(self.who(at, one))
                    .children(source),
            )
            .children(windows)
            .children(link)
            .children(credits.map(|(index, one)| self.credit(at, index, one)))
    }

    /// Those with a subscription, then those without.
    fn accounts(&self, report: &Report) -> Vec<El> {
        let both = report.accounts.iter().any(|one| one.unsupported);
        let sections = [("Reported usage", false), ("Connections", true)];
        let sections = sections.into_iter().filter_map(|(name, unsupported)| {
            let all = report.accounts.iter().enumerate();
            let accounts: Vec<El> = all
                .filter(|(_, one)| one.unsupported == unsupported)
                .map(|(at, one)| self.account(&at.to_string(), one))
                .collect();
            (!accounts.is_empty()).then(|| {
                col()
                    .role("group")
                    .label(name)
                    .gap(12.0)
                    .children(both.then(|| self.small(name)))
                    .children(accounts)
            })
        });
        let notices = report.notices.iter();
        let notices = notices.map(|notice| self.small(notice.as_str()));
        sections.chain(notices).collect()
    }
}

/// The panel in the pill over the message field.
pub(crate) fn view(app: &App, look: &Look, main: &Main) -> Option<Said> {
    let now = app.now;
    let report = main.limits_panel(now)?;
    let shown = Shown::new(look, main, now);
    let low = report
        .tightest()
        .is_some_and(|(_, window)| limits::left(window) < LOW);
    let ink = if low { look.waiting } else { look.muted };
    let more = match (report.summary(), report.accounts.as_slice()) {
        (Some(summary), _) => shown.small(summary),
        (None, [one]) => shown.who("summary", one),
        (None, all) => {
            let word = if all.len() == 1 {
                "account"
            } else {
                "accounts"
            };
            shown.small(format!("{} {word}", all.len()))
        }
    };
    let dismiss = el()
        .key(way_back(main, "limits-panel-dismiss"))
        .role("button")
        .focusable(true)
        .label("Dismiss usage limits")
        .help("Dismiss usage limits")
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        .on_press(once_still(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_limits_panel();
                // The button that had the keyboard is gone.
                crate::pane_view::focus_now(main, tx, crate::composer::FIELD, false);
            }
        }));
    let head = row().key("limits-panel-summary").child(more);
    let body = col()
        .key(way_back(main, "limits-panel"))
        .role("group")
        .label("Usage limits")
        .gap(8.0)
        .child(head)
        .child(
            col()
                .key(way_back(main, "limits-panel-body"))
                .max_h(280.0)
                .scroll(crate::issues_view::scrolls())
                .child(col().pr(8.0).gap(12.0).children(shown.accounts(&report))),
        );
    Some(Said {
        key: "limits-line",
        sign: &icons::GAUGE,
        ink,
        title: "Usage limits".to_owned(),
        more: None,
        body: Some(body),
        ends: vec![dismiss],
        alert: false,
        brief: false,
    })
}
