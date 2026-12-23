//! The list of pull requests where it cannot be read, where it ends, and a row's labels.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::pull_list::Entry;

use crate::app::{App, Main, settings};
use crate::issues_view::dot;
use crate::look::{Look, SMALL, TINY};

/// The most label chips a row lays out (`MAX_ROW_LABELS`); the rest only count toward its "+N".
const MOST_LABELS: usize = 3;
/// A list narrower than this has room for one chip.
const NARROW: f32 = 700.0;

fn press(look: &Look, key: &str, words: &str, run: fn(&mut Main)) -> El {
    Button::new(words)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                run(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
}

/// The ways on from a read that failed.
fn ways(look: &Look, main: &Main) -> Vec<El> {
    let settings = main.pulls.asks_to_sign_in().then(|| {
        press(look, "pulls-error-settings", "Open settings", |main| {
            main.open_settings(settings::Page::SourceControl);
        })
    });
    let retry = press(look, "pulls-retry", "Retry", Main::refresh_pulls);
    settings.into_iter().chain([retry]).collect()
}

/// Nothing was read.
pub(crate) fn failed(look: &Look, main: &Main, error: &str) -> El {
    crate::pulls_empty_view::notice(
        look,
        "Could not load pull requests",
        Some(error),
        ways(look, main),
    )
}

/// Under rows that are of an earlier read.
pub(crate) fn stale(look: &Look, main: &Main, error: &str) -> El {
    col()
        .key("pull-stale")
        .padding(10.0)
        .gap(8.0)
        .radius(8.0)
        .border(1.0, look.failed)
        .child(
            text(format!("{error} Showing the last pull requests loaded."))
                .key("pull-error")
                .role("alert")
                .font(SMALL)
                .color(look.text)
                .wrap(),
        )
        .child(row().gap(8.0).children(ways(look, main)))
}

/// Where the list ends though there is more.
pub(crate) fn narrow_the_search(look: &Look) -> El {
    col().key("pull-at-most").items_center().py(12.0).child(
        text("Narrow your search to find more pull requests.")
            .font(SMALL)
            .color(look.muted)
            .wrap(),
    )
}

/// The labels of a row: whole chips, and the rest folded into "+N" that says which.
pub(crate) fn labels(look: &Look, one: &Entry, wide: f32) -> Vec<El> {
    let room = if wide < NARROW { 1 } else { MOST_LABELS };
    let small = |words: String| text(words).font(TINY).color(look.muted).truncate();
    let mut chips: Vec<El> = { one.labels.iter() }
        .take(room)
        .map(|label| {
            row()
                .gap(4.0)
                .items_center()
                .child(dot(look, label.color.as_deref()))
                .child(small(label.name.clone()))
        })
        .collect();
    let folded: Vec<&str> = { one.labels.iter() }
        .skip(room)
        .map(|label| label.name.as_str())
        .collect();
    if !folded.is_empty() {
        let names = folded.join(", ");
        chips.push(
            row()
                .key(format!("pull-labels-more:{}", one.key()))
                .role("img")
                .label(format!("{} more labels: {names}", folded.len()))
                .help(names)
                .child(small(format!("+{}", folded.len()))),
        );
    }
    chips
}
