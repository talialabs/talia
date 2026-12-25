//! What a running turn warns of: a chip at the end of its "Working" line, and the list it opens
//! (`WorkingBarWarnings`).

use rune::{Align, El, ScrollSpec, Side, col, el, icon, row, text};
use talia_native_client::timeline::{Row, Warning};

use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::floats::Floats as _;
use crate::icons;
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::{pane_view, rows};

/// The key of the "Working" row, by which the list is open or not.
const ROW: &str = "working";
const CHIP: &str = "turn-warnings";

/// Whether the list of a turn is open in one of the panes, at the thread or at its side chat.
pub(crate) fn is_open(main: &Main) -> bool {
    let warns = |row: &Row| matches!(row, Row::Working { warnings, .. } if !warnings.is_empty());
    let shown = |main: &Main| {
        let beside = match main.surface() {
            Some(Surface::Side(thread)) => main.side_chat(thread),
            _ => None,
        };
        main.open.contains(ROW)
            && main.page().is_none()
            && (main.rows.iter().any(|entry| warns(&entry.row))
                || beside.is_some_and(|chat| chat.rows.iter().any(warns)))
    };
    { main.panes().into_iter() }.any(|pane| main.with_pane(pane, shown) == Some(true))
}

/// Where the list opens: the side chat of a pane can have a running turn as its thread has.
fn place(beside: Option<&str>) -> String {
    format!("{CHIP}:{}", beside.unwrap_or_default())
}

fn count(one: &Warning) -> Option<String> {
    (one.count > 1).then(|| format!("\u{d7}{}", one.count))
}

pub fn chip(
    look: &Look,
    main: &Main,
    beside: Option<&str>,
    warnings: &[Warning],
    open: bool,
) -> Option<El> {
    let (words, label) = match warnings {
        [] => return None,
        [one] => {
            let fallback = match count(one) {
                Some(count) => format!("Warning {count}"),
                None => "Warning".to_owned(),
            };
            let said = one.title.as_ref().unwrap_or(&one.words);
            let words = one.title.clone().unwrap_or(fallback);
            (words, format!("Show warning: {said}"))
        }
        many => {
            let words = format!("{} warnings", many.len());
            let label = format!("Show {words}");
            (words, label)
        }
    };
    let chip = row()
        .key(CHIP)
        .role("button")
        .focusable(true)
        .label(label)
        .opens_list(open, "turn-warnings-list", |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.fold(ROW);
            }
        })
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App, tx: &mut rune::Tx| rows::toggle(app, tx, ROW))
        .child(icon(&icons::ERROR, 14.0).color(look.waiting))
        .child(
            text(words)
                .font(SMALL_MEDIUM)
                .color(look.waiting)
                .max_w(176.0)
                .truncate(),
        );
    Some(pane_view::opens(main, &place(beside), chip))
}

/// The list, under the chip, and behind it what a press beside it closes.
pub fn list(look: &Look, main: &Main, beside: Option<&str>, warnings: &[Warning]) -> Vec<El> {
    if warnings.is_empty() {
        return Vec::new();
    }
    let close = |app: &mut App, tx: &mut rune::Tx| rows::toggle(app, tx, ROW);
    let scrim = crate::floats::scrim(
        "turn-warnings-scrim",
        pane_view::way_back(main, &place(beside)),
        close,
    );
    let entries = warnings.iter().enumerate().map(|(index, one)| {
        let title = one.title.as_ref().map(|title| {
            text(title.clone())
                .font(SMALL_MEDIUM)
                .color(look.waiting)
                .wrap()
        });
        let words = text(one.words.clone())
            .font(SMALL.lh(18.0))
            .color(look.text)
            .wrap_anywhere()
            .selectable(true);
        let entry = row()
            .key(one.id.clone())
            .role("article")
            .label("Warning")
            .py(8.0)
            .px(8.0)
            .gap(8.0)
            .child(
                el().pt(2.0)
                    .child(icon(&icons::ERROR, 14.0).color(look.waiting)),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .children(title)
                    .child(words),
            )
            .children(count(one).map(|count| text(count).font(TINY).color(look.faint)));
        match index {
            0 => entry,
            _ => entry.border_sides([1.0, 0.0, 0.0, 0.0], look.line),
        }
    });
    let heading = if warnings.len() == 1 {
        "Warning"
    } else {
        "Warnings"
    };
    let list = col()
        .key("turn-warnings-list")
        .surface("dialog")
        .label(heading)
        // Its words have nothing to press: Tab from the button comes to the list.
        .focusable(true)
        .anchored(
            pane_view::way_back(main, &place(beside)),
            Side::Bottom,
            Align::End,
            4.0,
        )
        .w(320.0)
        .max_h(240.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .on_escape(move |app: &mut App, tx: &mut rune::Tx| close(app, tx))
        .closes_when_left(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.fold(ROW);
            }
        })
        .children(entries.collect::<Vec<_>>());
    vec![scrim, list]
}
