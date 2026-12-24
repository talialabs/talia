//! The line that says where a conversation's context was compacted, as the web app's
//! `ContextCompactionTimelineRow` draws it.

use rune::{El, col, text};
use talia_native_client::time::{Millis, duration};

use crate::icons;
use crate::look::{Look, WORK};
use crate::rows;

/// `words`, and how long it took. A compaction that failed is red and says why.
pub fn line(look: &Look, words: &str, failure: Option<&str>, took: Option<Millis>) -> El {
    let failed = words.ends_with("failed");
    let (sign, ink, words_ink) = if failed {
        (&icons::ERROR, look.failed, look.failed)
    } else {
        (&icons::MINIMIZE, look.muted.alpha(0.7), look.muted)
    };
    let label = match failure {
        Some(reason) => format!("{words}: {reason}"),
        None => words.to_owned(),
    };
    let took = took.filter(|took| *took >= 1_000).map(|took| {
        text(duration(took))
            .font(WORK)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
            .ml(2.0)
    });
    let line = rows::work_line(sign, ink)
        .child(
            text(words)
                .font(WORK)
                .color(words_ink)
                .min_w(0.0)
                .truncate(),
        )
        .children(took);
    col()
        .pt(2.0)
        .pb(10.0)
        .role("separator")
        .label(label)
        .child(line)
        .children(failure.map(|reason| {
            col().pl(30.0).child(
                text(reason)
                    .font(WORK)
                    .color(look.muted)
                    .wrap_anywhere()
                    .selectable(true),
            )
        }))
}
