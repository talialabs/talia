//! The line of a turn's work where each turn is folded as one ("Fold each turn's work"): the web
//! app's `TurnFoldTimelineRow`.

use rune::{El, Tx, col, icon, row, text};
use talia_native_client::timeline::turn_fold::{Ending, History, Trouble, TurnEnd, retry_after};

use crate::app::App;
use crate::look::{BODY, Look, SMALL_MEDIUM};
use crate::rows::{Shown, chevron, toggle};
use crate::{diff_stat, failed, icons};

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
        Ending::Worked | Ending::Stopped => look.muted,
    };
    let said = match &end.woken {
        Some(woken) => format!("{woken}. {label}"),
        None => label.to_owned(),
    };
    let mut head = row()
        .key("fold")
        .h(32.0)
        .gap(6.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .children((end.ending == Ending::Failed).then(|| icon(&icons::ERROR, 12.0).color(ink)))
        .children(
            end.woken
                .as_ref()
                .map(|_| icon(&icons::BELL, 12.0).color(look.muted)),
        )
        .child(text(label).font(SMALL_MEDIUM).color(ink));
    if end.foldable {
        let toggles = key.to_owned();
        head = head
            .role("button")
            .label(said)
            .expanded(open)
            .focusable(true)
            .press_on_return()
            .keyboard_focus_only()
            .on_press(move |app: &mut App, tx: &mut Tx| toggle(app, tx, &toggles))
            .child(chevron(look, open));
    }
    let head = head.children(diff.map(|(added, removed)| {
        row()
            .grow(1.0)
            .justify_end()
            .child(diff_stat::view(look, added, removed))
    }));
    let under = match end.ending {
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
        _ => end.said.clone().map(|words| (words, look.text)),
    };
    let line = col()
        .pt(20.0)
        .pb(7.0)
        .child(head)
        .children(under.map(|(words, ink)| {
            text(words)
                .key("ending")
                .pt(8.0)
                .font(BODY)
                .color(ink)
                .wrap_anywhere()
                .selectable(true)
        }))
        // A turn that failed says its error here, so the Retry is here too.
        .children((shown.error.retry.as_ref()).map(|(run, asked)| {
            row()
                .pt(8.0)
                .child(failed::button(look, run, *asked, shown.pane))
        }));
    match shown.error.said {
        true => failed::heard(line, shown.pane),
        false => line,
    }
}

/// The words of a running turn's line, which open and close its work where not all of it shows.
pub(crate) fn working(look: &Look, words: String, history: Option<&History>) -> El {
    let said = text(words.as_str())
        .font(SMALL_MEDIUM)
        .color(look.muted)
        .font_features([(*b"tnum", 1)]);
    let trouble = history.and_then(|history| history.trouble).map(|trouble| {
        let (sign, ink) = match trouble {
            Trouble::Reconnecting => (&icons::SYNC, look.waiting),
            Trouble::TestsFailed(_) => (&icons::ERROR, look.failed),
        };
        row()
            .key("trouble")
            .gap(4.0)
            .items_center()
            .child(icon(sign, 12.0).color(ink))
            .child(text(trouble.words()).font(SMALL_MEDIUM).color(ink))
    });
    let line = row()
        .key("history")
        .gap(6.0)
        .items_center()
        .child(said)
        .children(trouble);
    let Some(history) = history.filter(|history| history.foldable) else {
        return line;
    };
    let (key, open) = (history.key.clone(), history.open);
    let name = match open {
        true => "Close work history",
        false => "Open work history",
    };
    line.role("button")
        .label(name)
        .expanded(open)
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .on_press(move |app: &mut App, tx: &mut Tx| toggle(app, tx, &key))
        .child(chevron(look, open))
}
