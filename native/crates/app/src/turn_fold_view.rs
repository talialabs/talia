//! The line of a turn's work where each turn is folded as one ("Fold each turn's work"): the web
//! app's `TurnFoldTimelineRow`.

use rune::{El, Tx, col, icon, row, text};
use talia_native_client::timeline::turn_fold::{Ending, History, Trouble, TurnEnd, retry_after};

use crate::app::App;
use crate::look::{BODY, Look, TINY, TINY_MEDIUM};
use crate::rows::{Shown, chevron, toggle};
use crate::{ask, diff_stat, failed, icons, navigate_view, pane_view, readable_error_view};

pub(crate) fn view(
    shown: &Shown,
    key: &str,
    label: &str,
    open: bool,
    diff: Option<(u64, u64)>,
    end: &TurnEnd,
) -> El {
    let look = shown.look;
    let ink = match end.ending {
        Ending::Failed => look.failed,
        Ending::Limited => look.waiting,
        Ending::Worked | Ending::Stopped => look.muted.alpha(0.85),
    };
    let said = match &end.woken {
        Some(woken) => format!("{woken}. {label}"),
        None => label.to_owned(),
    };
    let mut words = text(label)
        .font(TINY.lh(19.5))
        .color(ink)
        .font_features([(*b"tnum", 1)]);
    let mut sign = chevron(look, open).color(ink);
    // Its own colour says that it went wrong, under the pointer too.
    if matches!(end.ending, Ending::Worked | Ending::Stopped) {
        words = words.group_color(look.text);
        sign = sign.group_color(look.text);
    }
    let mut head = row()
        .key("fold")
        .h(24.0)
        .px(4.0)
        .gap(4.0)
        .items_center()
        .children((end.ending == Ending::Failed).then(|| icon(&icons::ERROR, 12.0).color(ink)))
        .children(
            end.woken
                .as_ref()
                .map(|_| icon(&icons::BELL, 12.0).color(ink)),
        )
        .child(words);
    if end.foldable {
        let toggles = key.to_owned();
        head = head
            .radius(6.0)
            .hover_group()
            .hover_fill(look.text.alpha(0.05))
            .role("button")
            .label(said)
            .expanded(open)
            .focusable(true)
            .press_on_return()
            .keyboard_focus_only()
            .on_press(move |app: &mut App, tx: &mut Tx| toggle(app, tx, &toggles))
            .child(sign);
    }
    let head = row()
        .items_center()
        .child(head)
        .children(diff.map(|(added, removed)| {
            row()
                .grow(1.0)
                .justify_end()
                .child(diff_stat::view(look, added, removed))
        }));
    let under = match end.ending {
        // It was not the user: its server went away, or the provider ended it.
        Ending::Stopped if end.interrupted.is_some() => end.interrupted.as_deref().map(|why| {
            let kept = if diff.is_some() {
                ". Changes so far are kept."
            } else {
                ""
            };
            (format!("Run interrupted: {why}{kept}"), look.muted)
        }),
        Ending::Stopped if diff.is_some() => Some((
            "Stopped by you. Changes so far are kept.".to_owned(),
            look.muted,
        )),
        Ending::Stopped => Some(("Stopped by you.".to_owned(), look.muted)),
        Ending::Limited if end.reset.is_some() => end.reset.map(|reset| {
            (
                retry_after(end.said.as_deref(), reset, shown.now),
                look.text,
            )
        }),
        _ => None,
    };
    // What a provider said comes apart; the words above are the app's own.
    let ours = under.is_some() || end.ending == Ending::Stopped;
    let raw = end.said.as_deref().filter(|_| !ours);
    let failure = raw.map(|raw| {
        let words = readable_error_view::view(look, key, raw, look.text, shown.code, shown.pane);
        col().key("ending").pt(8.0).px(4.0).child(words)
    });
    let line = col()
        .pt(16.0)
        .pb(4.0)
        .child(head)
        .children(under.map(|(words, ink)| {
            text(words)
                .key("ending")
                .pt(8.0)
                .px(4.0)
                .font(BODY)
                .color(ink)
                .wrap_anywhere()
                .selectable(true)
        }))
        .children(failure)
        // A turn that failed says its error here, so the Retry is here too.
        .children((shown.error.retry.as_ref()).map(|(run, asked)| {
            row()
                .pt(8.0)
                .px(4.0)
                .child(failed::button(look, run, *asked, shown.pane))
        }));
    match shown.error.said {
        true => failed::heard(line, shown.pane),
        false => line,
    }
}

/// The words of a running turn's line, which open and close its work where not all of it shows.
pub(crate) fn working(look: &Look, words: Option<String>, history: Option<&History>) -> Option<El> {
    let history = history.filter(|history| history.foldable);
    // What opens the work has words also where the pill says that it goes on.
    let words = words.or_else(|| history.map(|_| "Work history".to_owned()))?;
    let said = text(words)
        .font(BODY)
        .color(look.muted)
        .font_features([(*b"tnum", 1)]);
    let line = row().key("history").gap(6.0).items_center().child(said);
    let Some(history) = history else {
        return Some(line);
    };
    let (key, open) = (history.key.clone(), history.open);
    let name = match open {
        true => "Close work history",
        false => "Open work history",
    };
    let line = line
        .role("button")
        .label(name)
        .expanded(open)
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .on_press(move |app: &mut App, tx: &mut Tx| toggle(app, tx, &key))
        .child(chevron(look, open));
    Some(line)
}

/// At the end of a running turn's line: what waits, what is wrong, or else the lines it changed.
pub(crate) fn status(look: &Look, history: &History) -> Option<El> {
    let Some(trouble) = &history.trouble else {
        let (added, removed) = history.diff?;
        return Some(diff_stat::view(look, added, removed));
    };
    let (sign, ink) = match trouble {
        Trouble::Approval { .. } => (&icons::APPROVAL, look.waiting),
        Trouble::Question(_) => (&icons::QUESTION, look.working),
        Trouble::Reconnecting => (&icons::SYNC, look.waiting),
        Trouble::TestsFailed(_) | Trouble::SetupFailed => (&icons::ERROR, look.failed),
    };
    let words = trouble.words();
    let chip = row()
        .key("trouble")
        .h(22.0)
        .min_w(0.0)
        .gap(6.0)
        .radius(6.0)
        .items_center()
        .child(icon(sign, 12.0).color(ink))
        .child(
            text(words.as_str())
                .font(TINY_MEDIUM)
                .color(ink)
                .min_w(0.0)
                .truncate(),
        );
    let (chip, does) = match trouble {
        Trouble::Approval { row, .. } => {
            let key = row.clone();
            let chip =
                chip.px(8.0)
                    .fill(ink.alpha(0.1))
                    .on_press(move |app: &mut App, tx: &mut Tx| {
                        if let Some(main) = app.main_mut() {
                            main.show_approval_of(&key);
                            main.go_to_row(&key);
                            navigate_view::show(main, tx);
                        }
                    });
            (chip, "Scroll to approval")
        }
        Trouble::Question(_) => {
            let chip = chip.on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.show_waiting();
                    pane_view::focus(main, tx, ask::ANSWER);
                }
            });
            (chip, "Answer over the message field")
        }
        _ => return Some(chip),
    };
    Some(
        chip.role("button")
            .label(format!("{words}. {does}"))
            .help(format!("{words}\n{does}"))
            .focusable(true)
            .press_on_return()
            .keyboard_focus_only(),
    )
}
