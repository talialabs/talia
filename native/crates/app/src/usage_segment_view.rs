//! The pop-up of one login's part of a bar on the limits page (`SegmentPopover`): whose it is,
//! what is left and when it comes back, and its banked reset credits.

use rune::{El, Tx, col, el, row, text};
use rune_kit::{HoverCard, Placement, Popover};
use talia_native_client::limits;
use talia_native_client::time::Millis;
use talia_native_client::usage::pools::Segment;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::usage_segment::WAKE;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::sign_in_view::redacted;
use crate::usage_limits_view::mark;

const WIDTH: f32 = 288.0;
/// What the pop-up holds, which the keyboard goes into.
pub(crate) const BODY: &str = "usage-segment-body";
const LABEL: f32 = 72.0;

/// Tells the screen where the pointer is and keeps the wake it asks for.
fn hover(app: &mut App, tx: &mut Tx, told: impl FnOnce(&mut Main, Millis) -> Option<Millis>) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| told(main, now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

/// `bar` as what opens the pop-up of `part`.
pub(crate) fn trigger(bar: El, part: &str, open: bool) -> El {
    let (over, pressed, focused) = (part.to_owned(), part.to_owned(), part.to_owned());
    bar.role("button")
        .focusable(true)
        .expanded(open)
        .on_hover_change(move |app: &mut App, on: bool, tx: &mut Tx| {
            hover(app, tx, |main, now| {
                if on {
                    main.point_at_segment(&over, now)
                } else {
                    main.leave_segment(&over, now)
                }
            });
        })
        .on_focus_change(move |app: &mut App, on: bool, tx: &mut Tx| {
            let keyboard = tx.focus_visible();
            hover(app, tx, |main, now| {
                if !on {
                    return main.leave_segment(&focused, now);
                }
                if keyboard {
                    main.focus_segment(&focused);
                }
                None
            });
        })
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            main.press_segment(&pressed);
            // A key's press goes on in the pop-up, where Tab reaches its buttons.
            if tx.press_point().is_none() && main.usage_segment().is_some_and(|(_, on)| on) {
                tx.focus(BODY, false);
            }
        })
}

fn line(look: &Look, label: &str, value: El) -> El {
    row()
        .gap(12.0)
        .items_start()
        .child(text(label).font(SMALL).color(look.muted).w(LABEL))
        .child(value.grow(1.0).min_w(0.0))
}

fn said(look: &Look, label: &str, value: impl Into<String>) -> El {
    let value = text(value.into()).font(SMALL).color(look.text).wrap();
    line(look, label, value)
}

/// Under a rule, as every group but the first.
fn group(look: &Look, lines: Vec<El>) -> Option<El> {
    (!lines.is_empty()).then(|| {
        col()
            .gap(10.0)
            .child(el().w_full().h(1.0).fill(look.line))
            .child(col().gap(4.0).children(lines))
    })
}

fn contents(app: &App, look: &Look, main: &Main, one: &Segment, window: &str, part: &str) -> El {
    let now = main.usage.limits_now();
    let name = { one.name.as_deref() }.unwrap_or(limits::driver_name(&one.driver));
    let address = (!one.email.is_empty()).then(|| {
        let shown = main.segment_address_shown(part);
        let (face, help) = if shown {
            (one.email.as_str(), "Click to hide email")
        } else {
            ("••••••", "Click to reveal email")
        };
        let face = text(face).font(SMALL).color(look.muted).wrap();
        let part = part.to_owned();
        let label = "Toggle account email visibility".to_owned();
        row().child(redacted(
            "usage-segment-email",
            label,
            help,
            face,
            move |main| {
                main.toggle_segment_address(&part);
            },
        ))
    });
    let who = col()
        .gap(2.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(mark(look, &one.driver))
                .child(
                    text(name)
                        .font(SMALL_MEDIUM)
                        .color(look.title)
                        .min_w(0.0)
                        .truncate(),
                ),
        )
        .children(address);

    let mut account = Vec::new();
    account.extend({ one.plan.as_deref() }.map(|plan| said(look, "Plan", plan)));
    if !one.place.is_empty() {
        let how = if one.signed_in { "Signed in" } else { "Via" };
        account.push(said(look, how, one.place.as_str()));
    }

    let word = if limits::shows_used() { "Used" } else { "Left" };
    let passed = one.window.passed;
    let share = if passed {
        limits::after_reset(one.window.checks).to_owned()
    } else {
        format!("{}%", limits::share_shown(one.remaining))
    };
    let mut usage = vec![said(look, word, share)];
    if passed {
        usage.extend((one.resets_at).map(|at| said(look, "Reset", limits::clock_time(at, now))));
        usage.push(said(
            look,
            "Last read",
            limits::clock_time(one.read_at, now),
        ));
    } else if let Some(at) = one.resets_at {
        // Beside "Resets" the word is not said twice.
        let within = { one.resets.as_deref() }
            .map(|words| words.strip_prefix("resets ").unwrap_or(words).to_owned());
        let when = [within, Some(limits::clock_time(at, now))];
        let when = when
            .into_iter()
            .flatten()
            .map(|words| text(words).font(SMALL).color(look.text).wrap());
        usage.push(line(look, "Resets", col().children(when)));
    }
    if let Some(left) = one.time_left {
        let words = format!("{} by now", limits::share_words(left));
        usage.push(said(look, "Even pace", words));
    }
    if one.restores > 0 {
        let words = format!("+{}% of pool", one.restores);
        usage.push(said(look, "Restores", words));
    }

    let offers = app.credit_offers().into_iter().enumerate();
    let theirs = offers.filter(|(_, offer)| offer.login == one.login && offer.driver == one.driver);
    let credits = theirs.map(|(at, offer)| {
        let why_not = app.credit_why_not(&offer);
        let window = window.to_owned();
        let summary = offer.summary.clone();
        let action = offer.action;
        let off = why_not.is_some();
        let line = row()
            .gap(12.0)
            .items_center()
            .child(
                text(summary)
                    .font(TINY)
                    .color(look.muted)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                Button::new(action)
                    .variant(Variant::Outline)
                    .size(Size::Xs)
                    .disabled(off)
                    .build(look.paint())
                    .on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.close_segment();
                        }
                        app.ask_credit(offer.clone(), &window);
                    })
                    .key(format!("usage-segment-credit:{at}")),
            );
        col()
            .gap(2.0)
            .child(line)
            .children(why_not.map(|why| text(why).font(TINY).color(look.muted).wrap()))
    });
    col()
        .gap(10.0)
        .child(who)
        .children(group(look, account))
        .children(group(look, usage))
        .children(group(look, credits.collect()))
}

/// The pop-up of `part`, over the bar keyed `key`.
#[expect(clippy::too_many_arguments, reason = "all of it is of one bar")]
pub(crate) fn pop_up(
    app: &App,
    look: &Look,
    main: &Main,
    one: &Segment,
    window: &str,
    part: &str,
    key: &str,
    pressed: bool,
    layer: &mut Vec<El>,
) {
    let body = contents(app, look, main, one, window, part);
    let label = { one.name.as_deref() }.unwrap_or(limits::driver_name(&one.driver));
    let label = format!("Usage limits of {label}");
    if pressed {
        let (back, bar) = (key.to_owned(), key.to_owned());
        Popover::new("usage-segment")
            .anchor_key(key)
            .label(label.clone())
            .placement(Placement::Top)
            .width(WIDTH)
            .open(true)
            // A press on another part of a bar opens that one's.
            .non_blocking_dismiss(true)
            .close_on_escape(true)
            .on_close(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_segment();
                }
            })
            .child(
                col()
                    .key(BODY)
                    .role("group")
                    .label(label)
                    .focusable(true)
                    // One that opened by itself: a pointer's press leaves the keyboard on the bar.
                    .on_mount(move |_: &mut App, tx: &mut Tx| {
                        if !tx.focus_within(bar.as_str()) {
                            tx.focus(BODY, false);
                        }
                    })
                    .on_escape(move |app: &mut App, tx: &mut Tx| {
                        let within = tx.focus_within(BODY);
                        let Some(main) = app.main_mut() else {
                            return;
                        };
                        if within {
                            main.give_back_segment();
                            tx.focus(back.as_str(), true);
                        } else {
                            main.close_segment();
                        }
                    })
                    // The keyboard went on to something else.
                    .on_focus_within_change(|app: &mut App, within: bool, tx: &mut Tx| {
                        if !within
                            && tx.focus_visible()
                            && let Some(main) = app.main_mut()
                        {
                            main.left_segment();
                        }
                    })
                    .child(body),
            )
            .build_overlay(&look.kit, layer);
        return;
    }
    let (over, within) = (part.to_owned(), part.to_owned());
    HoverCard::new("usage-segment-card")
        .anchor_key(key)
        .open(true)
        .placement(Placement::Top)
        .width(WIDTH)
        .label(label)
        .on_hover_tx(move |app: &mut App, on: bool, tx: &mut Tx| {
            hover(app, tx, |main, now| {
                if on {
                    main.stay_in_segment();
                    None
                } else {
                    main.leave_segment(&over, now)
                }
            });
        })
        .child(crate::glance_card_view::keeps_presses(
            col()
                .padding(8.0)
                .on_focus_within_change(move |app: &mut App, on: bool, tx: &mut Tx| {
                    hover(app, tx, |main, now| {
                        if on {
                            main.stay_in_segment();
                            None
                        } else {
                            main.leave_segment(&within, now)
                        }
                    });
                })
                .child(body),
        ))
        .build_overlay(&look.kit, layer);
}
