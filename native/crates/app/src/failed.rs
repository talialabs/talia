//! A failed run is said once: by its row in the conversation, which has "Retry", and else by
//! "Run failed" over the message field.

use rune::{El, LiveRegion, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::readable_error;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::PaneId;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::notices_over_view::{Said, words};
use crate::pill_view::{is_still, once_still};
use crate::{actions, keys, pane_view};

/// A "Retry" starts a run and comes up by itself, under a resting pointer too: the pointer's press
/// goes through [`keys::meant_for`], and only once it has been there for the time of a double
/// click. A press begun on the Retry of one run cannot end on that of another.
pub(crate) fn presses(
    button: El,
    run: &str,
    pane: PaneId,
    act: impl Fn(&mut Main) + Clone + 'static,
) -> El {
    pressed_where(button, run, pane, false, act)
}

/// The same; `in_pill` it also has to have stood still.
fn pressed_where(
    button: El,
    run: &str,
    pane: PaneId,
    in_pill: bool,
    act: impl Fn(&mut Main) + Clone + 'static,
) -> El {
    let (came, pressed) = (run.to_owned(), run.to_owned());
    let pointed = keys::meant_for(act.clone());
    // Without the pointer: not while a list, a dialog or the details card lies over the window.
    let keyed = keys::answers(move |app| {
        if let Some(main) = app.main_mut() {
            act(main);
        }
    });
    let button = button
        .on_mount(move |app: &mut App, tx: &mut Tx| {
            let clock = tx.clock();
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.retry_came(&came, clock);
                }
            });
        })
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if tx.press_point().is_none() {
                return keyed(app, tx);
            }
            let (clock, double) = (tx.clock(), tx.double_click_interval());
            let been = pane_view::act_in(app, pane, |app| {
                (app.main_mut()).is_some_and(|main| {
                    (!in_pill || is_still(main, clock)) && main.takes_retry(&pressed, clock, double)
                })
            });
            if been {
                pointed(app, tx);
            }
        });
    actions::pinned(run, button)
}

/// The Retry on the row of the error.
pub(crate) fn button(look: &Look, run: &str, asked: bool, pane: PaneId) -> El {
    let words = if asked { "Retrying..." } else { "Retry" };
    let button = Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .disabled(asked)
        .build(look.paint())
        .key("retry")
        .label(words);
    match asked {
        true => actions::pinned(run, button),
        false => presses(button.press_on_return(), run, pane, Main::retry_failed),
    }
}

/// The row that says the thread's error tells a screen reader, once.
pub(crate) fn heard(row: El, pane: PaneId) -> El {
    row.on_mount(move |app: &mut App, tx: &mut Tx| {
        let words = pane_view::act_in(app, pane, |app| {
            app.main_mut().and_then(Main::unheard_error)
        });
        if let Some(words) = words {
            tx.announce(words, LiveRegion::Assertive);
        }
    })
}

/// "Run failed", in the pill over the message field.
pub(crate) fn strip(look: &Look, main: &Main) -> Option<Said> {
    let failure = main.failure()?;
    let retry = failure.retry.as_ref().map(|failed| {
        let label = if failure.retrying {
            "Retrying..."
        } else {
            "Retry"
        };
        let button = row()
            .key("retry")
            .h(24.0)
            .px(8.0)
            .radius(8.0)
            .items_center()
            .role("button")
            .label(label)
            .child(text(label).font(SMALL_MEDIUM).color(look.muted));
        if failure.retrying {
            button.aria_disabled(true)
        } else {
            let button = button.focusable(true).hover_fill(look.hover);
            pressed_where(button, &failed.run, main.pane(), true, Main::retry_failed)
        }
    });
    let dismiss = el()
        .key("dismiss")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Dismiss error")
        .help("Dismiss error")
        .hover_fill(look.hover)
        .on_press(once_still(|app: &mut App, _| {
            if let Some(main) = app.main_mut() {
                main.dismiss_failure();
            }
        }))
        .child(icon(&icons::CLOSE, 14.0).color(look.muted));
    Some(Said {
        key: "failed-run",
        sign: &icons::ERROR,
        ink: look.failed,
        title: "Run failed".to_owned(),
        body: (failure.whole != failure.words).then(|| words(look, &failure.whole)),
        more: Some(failure.words),
        ends: retry.into_iter().chain([dismiss]).collect(),
        alert: true,
        brief: false,
    })
}

/// What the field says of the last thing that did not work, on one line.
pub fn notice(look: &Look, main: &Main, whole: &str) -> El {
    let words = readable_error::line(whole);
    let (more, all) = details(look, main, &words, whole);
    let line = row()
        .min_h(24.0)
        .gap(6.0)
        .items_center()
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(words)
                    .font(TINY)
                    .color(look.failed)
                    .min_w(0.0)
                    .truncate()
                    .selectable(true),
            ),
        )
        .children(more);
    col()
        .key("notice")
        .role("alert")
        .pl(14.0)
        .pr(8.0)
        .py(4.0)
        .child(line)
        .children(all)
}

/// More than this may not fit on the line in a narrow pane.
const SHORT: usize = 50;
/// How high all of an error gets before it scrolls.
const DETAILS: f32 = 160.0;

/// "Show details" of a failure whose line may leave something out, and all of it once that is
/// pressed (`NoticeFace` of refurnish's pill).
fn details(look: &Look, main: &Main, line: &str, whole: &str) -> (Option<El>, Option<El>) {
    if line == whole.trim() && line.chars().count() <= SHORT {
        return (None, None);
    }
    let open = main.told_whole.as_deref() == Some(whole);
    let (label, sign) = match open {
        true => ("Hide details", &icons::CHEVRON_DOWN),
        false => ("Show details", &icons::CHEVRON),
    };
    let words = whole.to_owned();
    let more = el()
        .key("details")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .expanded(open)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.told_whole = (!open).then(|| words.clone());
            }
        })
        .child(icon(sign, 14.0).color(look.muted));
    let all = open.then(|| {
        col()
            .key("details-all")
            .role("group")
            .label("Error details")
            .max_h(DETAILS)
            .pr(8.0)
            .pb(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                text(whole)
                    .font(TINY)
                    .color(look.muted)
                    .wrap_anywhere()
                    .selectable(true),
            )
    });
    (Some(more), all)
}
