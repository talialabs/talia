//! The line across a conversation where its context was compacted, as the web app's
//! `TimelineSystemDivider` draws it.

use rune::{El, col, el, icon, row, text};

use crate::icons;
use crate::look::{Look, SMALL};

/// `words` between two rules. A compaction that failed is red and says why.
pub fn line(look: &Look, words: &str, failure: Option<&str>) -> El {
    let failed = words.ends_with("failed");
    let ink = if failed { look.failed } else { look.muted };
    let sign = if failed {
        &icons::ERROR
    } else {
        &icons::MINIMIZE
    };
    let rule = || el().grow(1.0).min_w(16.0).h(1.0).fill(look.line);
    let label = match failure {
        Some(reason) => format!("{words}: {reason}"),
        None => words.to_owned(),
    };
    col()
        .py(8.0)
        .gap(4.0)
        .role("separator")
        .label(label)
        .child(
            row()
                .gap(12.0)
                .items_center()
                .child(rule())
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(icon(sign, 14.0).color(ink))
                        .child(text(words).font(SMALL).color(ink)),
                )
                .child(rule()),
        )
        .children(failure.map(|reason| {
            text(reason)
                .font(SMALL)
                .color(look.muted)
                .wrap_anywhere()
                .selectable(true)
        }))
}
