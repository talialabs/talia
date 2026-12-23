//! The File tab of the panel: a file of the thread's folder with its lines numbered, at the line
//! the link named.

use std::sync::Arc;

use rune::{El, GrowthSpec, ScrollSpec, col, el, row, text};

use crate::app::App;
use crate::app::conversation::Opened;
use crate::file_tools_view;
use crate::look::{Look, SMALL, TINY};

/// The viewport, to scroll it to a line.
pub const SCROLL: &str = "file";

const LINE: f32 = 18.0;

/// The key of the line with this number.
#[must_use]
pub fn line_key(number: u32) -> String {
    format!("line:{number}")
}

pub fn view(look: &Look, app: &App, path: &str, dark: bool, stacked: bool) -> El {
    let main = app.main();
    let opened = main.and_then(|main| main.opened_file(path));
    let line = main.and_then(|main| main.opened_line(path));
    let buttons = main
        .map(|main| crate::browse_view::file_buttons(app, main, path, dark, stacked))
        .unwrap_or_default();
    let head = row()
        .key("file-head")
        .h(36.0)
        .px(12.0)
        .gap(4.0)
        .items_center()
        .child(
            text(path)
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(main.map_or_else(Vec::new, |main| file_tools_view::head(look, main, path)))
        .children(buttons);
    if let Some(body) = main.and_then(|main| file_tools_view::body(app, main, path, dark)) {
        return col().grow(1.0).min_h(0.0).child(head).child(body);
    }
    let body = match opened {
        Some(Opened::Ready {
            lines, truncated, ..
        }) => {
            let note = truncated.then(|| {
                col().px(12.0).pb(4.0).child(
                    text("The file is large. Only its beginning is shown.")
                        .font(TINY)
                        .color(look.muted),
                )
            });
            col()
                .grow(1.0)
                .min_h(0.0)
                .children(note)
                .child(listing(Arc::clone(lines), line, dark))
        }
        Some(Opened::Failed(reason)) => said(look, reason),
        _ => said(look, "Loading..."),
    };
    col().grow(1.0).min_h(0.0).child(head).child(body)
}

fn said(look: &Look, words: &str) -> El {
    col()
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn listing(lines: Arc<[String]>, marked: Option<u32>, dark: bool) -> El {
    let count = lines.len();
    let width = f32::from(u8::try_from(count.to_string().len()).unwrap_or(9)) * 8.0 + 12.0;
    let rows = col()
        .key("lines")
        .role("list")
        .w_full()
        .pb(12.0)
        .selection_group(true)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            LINE,
            |_: &App, index| line_key(number(index)).into(),
            move |app: &App, index| {
                let Some(words) = lines.get(index) else {
                    return el();
                };
                let look = app.look(dark);
                let at = number(index);
                let line = row()
                    .min_h(LINE)
                    .px(8.0)
                    .gap(10.0)
                    .child(
                        row().w(width).justify_end().child(
                            text(at.to_string())
                                .font(SMALL.mono().lh(LINE))
                                .color(look.muted),
                        ),
                    )
                    .child(
                        text(words.as_str())
                            .font(SMALL.mono().lh(LINE))
                            .color(look.text)
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap_anywhere()
                            .selectable(true),
                    );
                if marked == Some(at) {
                    line.fill(look.hover)
                } else {
                    line
                }
            },
        );
    col()
        .key(SCROLL)
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(rows)
}

fn number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}
