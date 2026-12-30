//! The row at the foot of the thread list while a limit is nearly used up (`SidebarNoticeRow.tsx`,
//! `SidebarUsageLimitWarning.tsx`).

use rune::{El, el, icon, row, text};
use talia_native_client::limits::{after_reset, duration, share_shown, share_words, shows_used};
use talia_native_parts::list;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM};

pub(crate) fn view(app: &App, look: &Look, main: &Main) -> Option<El> {
    const HIDE: &str = "Hide until it resets";
    let low = app.low_limit(main)?;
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
        .w_full()
        .min_h(36.0)
        .px(8.0)
        .py(2.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .hover_fill(look.waiting.alpha(0.06))
        .on_press(crate::limits::open_limits)
        .child(icon(&icons::WARNING, 16.0).color(look.waiting))
        .child(
            text(name)
                .font(SMALL_MEDIUM)
                .color(look.title)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(list::under(text(detail).font(SMALL).color(look.muted)));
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
    // It takes the place of the figure.
    let over = row()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pr(6.0)
        .items_center()
        .justify_end()
        .child(list::over(hide));
    Some(
        el().key("low-limit-row")
            .mx(8.0)
            .mb(4.0)
            .radius(8.0)
            .fill(look.waiting.alpha(0.12))
            .hover_group()
            .child(open)
            .child(over),
    )
}
