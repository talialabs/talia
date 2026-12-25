//! A failed run is said once: by its row in the conversation, which has "Retry", and else by
//! "Run failed" over the message field.

use rune::{El, LiveRegion, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::readable_error;

use crate::app::PaneId;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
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
                (app.main_mut()).is_some_and(|main| main.takes_retry(&pressed, clock, double))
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
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .disabled(asked)
        .build(&look.kit)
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

pub fn strip(look: &Look, main: &Main) -> Option<El> {
    let failure = main.failure()?;
    let retry = failure.retry.as_ref().map(|failed| {
        let words = if failure.retrying {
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
            .label(words)
            .child(text(words).font(SMALL_MEDIUM).color(look.muted));
        if failure.retrying {
            button.aria_disabled(true)
        } else {
            let button = button.focusable(true).hover_fill(look.hover);
            presses(button, &failed.run, main.pane(), Main::retry_failed)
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
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.dismiss_failure();
            }
        })
        .child(icon(&icons::CLOSE, 14.0).color(look.muted));
    let (more, all) = details(look, main, &failure.words, &failure.whole);
    let words = text(failure.words)
        .font(SMALL)
        .color(look.text)
        .min_w(0.0)
        .truncate()
        .selectable(true);
    let line = row()
        .h(34.0)
        .pt(2.0)
        .pl(13.0)
        .pr(8.0)
        .gap(6.0)
        .items_center()
        .child(icon(&icons::ERROR, 14.0).color(look.failed))
        .child(text("Run failed").font(SMALL_MEDIUM).color(look.failed))
        .child(col().grow(1.0).min_w(0.0).child(words))
        .children(more)
        .children(retry)
        .child(dismiss);
    Some(
        col()
            .key("failed-run")
            .role("alert")
            .child(line)
            .children(all.map(|all| all.pl(33.0))),
    )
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
