//! The row at the foot of the thread list while a limit is nearly used up (`SidebarNoticeRow.tsx`,
//! `SidebarUsageLimitWarning.tsx`).

use rune::{El, el, icon, row, text};
use talia_native_client::limits::{
    Tight, after_reset, duration, share_shown, share_words, shows_used,
};
use talia_native_parts::list;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM};

/// Two lines of words, whatever they are: the list above never moves because they change.
const HEIGHT: f32 = 36.0;

/// The warning, or its empty room while the pointer is at work in the list (`low_limits::Room`).
pub(crate) fn view(app: &App, look: &Look, main: &Main, wide: f32) -> Option<El> {
    let low = app.low_limit(main);
    if !app.low_limit_has_room(main, wide, low.is_some()) {
        return None;
    }
    let shown = match low {
        Some(low) => warning(app, look, low),
        None => el().key("low-limit-room"),
    };
    Some(shown.h(HEIGHT).mx(8.0).mb(4.0))
}

fn warning(app: &App, look: &Look, low: Tight) -> El {
    const HIDE: &str = "Hide until it resets";
    let name = low.name();
    let resets = { low.resets_at }.filter(|&at| at > app.now);
    let resets = resets.map(|at| duration(at - app.now));
    let words = if low.passed {
        after_reset(low.checks).to_owned()
    } else {
        share_words(low.left)
    };
    let figure = if low.passed || shows_used() {
        words.clone()
    } else {
        format!("{}%", share_shown(low.left))
    };
    let detail = match &resets {
        Some(resets) => format!("{figure} · {resets}"),
        None => figure,
    };
    let spoken = [
        Some(format!("{name}: {words}")),
        resets.map(|resets| format!("Resets in {resets}")),
        Some("Open usage".to_owned()),
    ];
    let spoken: Vec<String> = spoken.into_iter().flatten().collect();
    let open = row()
        .key("low-limit")
        .role("link")
        .focusable(true)
        .press_on_return()
        .label(spoken.join(". "))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .pl(8.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .hover_fill(look.waiting.alpha(0.06))
        .on_press(crate::limits::open_limits)
        .child(icon(&icons::WARNING, 16.0).color(look.waiting))
        // Side by side, or one under the other where the list is too narrow for that.
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .flex_wrap()
                .items_center()
                .child(
                    text(name.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.title)
                        .grow(1.0)
                        .max_w_full()
                        .pr(8.0)
                        .truncate()
                        .help_when_truncated(name),
                )
                .child(
                    text(detail)
                        .font(SMALL)
                        .color(look.muted)
                        .max_w_full()
                        .truncate(),
                ),
        );
    // It has a place of its own at the end, kept free also without the pointer: the figure is what
    // the row is for, and stays to be read while the pointer is on the cross.
    let hide = el()
        .key(format!("hide-limit:{}", low.key()))
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(HIDE)
        .help(HIDE)
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        // The next low limit comes up in this place: the second press of a double click is not
        // about that one.
        .on_press(crate::keys::meant(move |app: &mut App, _| {
            app.hide_limit(&low);
        }));
    row()
        .key("low-limit-row")
        .gap(2.0)
        .pr(4.0)
        .items_center()
        .radius(8.0)
        .fill(look.waiting.alpha(0.12))
        .hover_group()
        .child(open)
        .child(list::over(hide))
}
