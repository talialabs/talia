//! The tab of a file: a file of the thread's folder with its lines numbered, at the line
//! the link named.

use std::sync::Arc;

use rune::{El, col, row, text};

use crate::app::conversation::Opened;
use crate::app::{App, Main};
use crate::file_tools_view;
use crate::look::{Look, SMALL, TINY};

/// The viewport, to scroll it to a line.
pub const SCROLL: &str = "file";

/// The key of the line with this number.
#[must_use]
pub fn line_key(number: u32) -> String {
    format!("line:{number}")
}

pub fn view(look: &Look, app: &App, main: &Main, path: &str, dark: bool, stacked: bool) -> El {
    let line = main.opened_line(path);
    let buttons = crate::browse_view::file_buttons(app, main, path, dark, stacked);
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
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(file_tools_view::head(look, main, path))
        .children(buttons);
    // A page has no lines to look through; the field waits for the source.
    let found = { main.shows_lines(path) }
        .then(|| crate::browse_view::find_bar(look, main, path))
        .flatten();
    if let Some(body) = file_tools_view::body(app, main, path, dark) {
        let comments = { main.shows_lines(path) }
            .then(|| crate::diff_comments::of_file(app, main, path, dark))
            .flatten();
        return col()
            .grow(1.0)
            .min_h(0.0)
            .child(head)
            .children(found)
            .child(body)
            .children(comments);
    }
    let body = match main.opened_file(path) {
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
                .child(crate::browse_view::listing(
                    app,
                    main,
                    path,
                    Arc::clone(lines),
                    line,
                    dark,
                ))
        }
        Some(Opened::Failed(reason)) => said(look, reason),
        _ => said(look, "Loading..."),
    };
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .children(found)
        .child(body)
}

fn said(look: &Look, words: &str) -> El {
    col()
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}
