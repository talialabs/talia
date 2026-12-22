//! "Run failed": why the last run of the open thread failed, over the message field, with what
//! sends its message again.

use rune::{El, col, el, icon, row, text};

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM};

pub fn strip(look: &Look, main: &Main) -> Option<El> {
    let failure = main.failure()?;
    let retry = failure.retry.is_some().then(|| {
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
            button
                .focusable(true)
                .hover_fill(look.hover)
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.retry_failed();
                    }
                })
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
    let words = text(failure.words)
        .font(SMALL)
        .color(look.text)
        .min_w(0.0)
        .truncate()
        .selectable(true);
    Some(
        row()
            .key("failed-run")
            .role("alert")
            .h(34.0)
            .pt(2.0)
            .pl(13.0)
            .pr(8.0)
            .gap(6.0)
            .items_center()
            .child(icon(&icons::ERROR, 14.0).color(look.failed))
            .child(text("Run failed").font(SMALL_MEDIUM).color(look.failed))
            .child(col().grow(1.0).min_w(0.0).child(words))
            .children(retry)
            .child(dismiss),
    )
}
