//! The tab of a file: a file of the thread's folder with its lines numbered, at the line
//! the link named.

use std::sync::Arc;

use rune::{El, col, row, text};
use talia_native_parts::wait::after_a_moment;

use crate::app::conversation::Opened;
use crate::app::file_tools::whole::{Whole, Why};
use crate::app::{App, Main};
use crate::file_tools_view;
use crate::late::{self, Told, What};
use crate::look::{Look, SMALL};
use crate::no_preview_view;

/// The viewport, to scroll it to a line.
pub const SCROLL: &str = "file";

/// The list of the lines.
pub(crate) const LINES: &str = "lines";

/// The key of the line with this number.
#[must_use]
pub fn line_key(number: u32) -> String {
    format!("line:{number}")
}

/// The path of the file and what is done with it, over the file and the tree beside it, and over the
/// tree in its place: the same rows, so that the button of the tree keeps the keyboard.
pub fn head(look: &Look, app: &App, main: &Main, path: &str, dark: bool, stacked: bool) -> El {
    let buttons = crate::browse_view::file_buttons(app, main, path, dark, stacked);
    let browsing = stacked && main.browsing.as_deref() == Some(path);
    // The ways to look at a file that the tree stands in the place of are of no use.
    let views = file_tools_view::head(look, main, path).filter(|_| !browsing);
    // Beside them and the buttons a narrow pane has no room for the name, nor for all the buttons.
    let (beside, under) = if stacked {
        (None, views)
    } else {
        (views, None)
    };
    let line = row()
        .key("file-head-line")
        .h(36.0)
        .gap(4.0)
        .items_center()
        .child(crate::browse_view::steps(look, main, path, stacked))
        .children(beside)
        .children(buttons);
    col()
        .key("file-head")
        .px(12.0)
        .child(line)
        .children(under.map(|views| row().key("file-head-views").pb(6.0).child(views)))
}

/// Over the lines of a file whose read was cut: what becomes of the rest. None once that is here.
fn rest(look: &Look, main: &Main, path: &str) -> Option<El> {
    let fresh = main.whole_of(path).filter(|_| main.whole_is_fresh(path));
    let told = match fresh {
        Some(Whole::Got { lines: Some(_), .. }) => return None,
        Some(Whole::Got { lines: None, .. } | Whole::Failed(Why::TooLarge)) => {
            Told::plain("The file is large. Only its beginning is shown.")
        }
        _ => late::told(What::RestOfFile, &main.whole_stand(path))
            .unwrap_or_else(|| Told::plain("The file is large. Loading the rest of it...")),
    };
    let again = told.retry.map(|asked| {
        let (of, still) = (path.to_owned(), path.to_owned());
        let press = move |main: &mut Main| main.retry_whole(&of);
        let button = late::retry(look.paint(), What::RestOfFile, asked, press);
        late::to_place(button, LINES, move |main| main.offers_whole(&still))
    });
    let line = late::line(look, "file-rest", &told, again);
    Some(line.px(12.0).pb(4.0))
}

pub fn view(look: &Look, app: &App, main: &Main, path: &str, dark: bool) -> El {
    let line = main.opened_line(path);
    // A page has no lines to look through; the field waits for the source.
    let found = { main.shows_lines(path) }
        .then(|| crate::browse_view::find_bar(look, main, path))
        .flatten();
    if let Some(body) = file_tools_view::body(app, main, path, dark) {
        return col().grow(1.0).min_h(0.0).children(found).child(body);
    }
    let body = match main.opened_file(path) {
        Some(Opened::Ready {
            lines, truncated, ..
        }) => {
            let note = truncated.then(|| rest(look, main, path)).flatten();
            let lines = match main.whole_of(path) {
                Some(Whole::Got {
                    lines: Some(all), ..
                }) if *truncated => Arc::clone(all),
                _ => Arc::clone(lines),
            };
            col()
                .grow(1.0)
                .min_h(0.0)
                .children(note)
                .child(crate::browse_view::listing(
                    app, main, path, lines, line, dark,
                ))
        }
        Some(Opened::Binary) => no_preview_view::of_file(look, app, main, path),
        Some(Opened::Failed(reason)) => said(look, reason),
        _ => after_a_moment("file-loading", said(look, "Loading...")),
    };
    col().grow(1.0).min_h(0.0).children(found).child(body)
}

fn said(look: &Look, words: &str) -> El {
    col()
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}
