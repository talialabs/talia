//! A notebook as its cells and their saved outputs (`NotebookPreview.tsx`). Nothing is run, and
//! its Markdown loads nothing and its links do nothing.

use rune::{El, ScrollSpec, SurfaceFit, col, el, row, text};
use talia_native_client::file_tools::markdown;
use talia_native_client::file_tools::notebook::{Cell, Kind, Output};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::Main;
use crate::app::file_tools::notebook::{Drawn, Read};
use crate::look::{Look, SMALL, TINY};
use crate::{code_blocks_view, tables};

/// The tallest the source of a cell stands before it scrolls.
const SOURCE: f32 = 360.0;
/// The most an output's picture takes (`max-h-96`, and the width of the page).
const PICTURE: (f32, f32) = (640.0, 384.0);

pub(super) fn view(look: &Look, main: &Main, path: &str, read: &Read) -> El {
    let book = match &read.book {
        Ok(book) => book,
        Err(why) => return said(look, why.words()),
    };
    let count = book.cells.len();
    let cells = if count == 1 { "cell" } else { "cells" };
    let head = col()
        .px(12.0)
        .py(8.0)
        .gap(2.0)
        .child(
            text(format!("{count} {cells} · {}", book.language))
                .font(TINY)
                .color(look.muted),
        )
        .child(
            text("Saved outputs only. Code is never executed.")
                .font(TINY)
                .color(look.muted),
        );
    let shown = main.notebook_cells(path).min(count);
    let drawn = book.cells.iter().take(shown).enumerate();
    let drawn = drawn.map(|(at, one)| cell(look, main, read, path, at, one, &book.language));
    let empty = (count == 0).then(|| {
        text("This notebook is empty.")
            .font(SMALL)
            .color(look.muted)
    });
    let more = (shown < count).then(|| {
        let of = path.to_owned();
        let words = format!("Show more cells ({} remaining)", count - shown);
        row().child(
            Button::new(words)
                .variant(Variant::Outline)
                .size(Size::Sm)
                .build(look.paint())
                .key("notebook-more")
                .on_press(move |app: &mut crate::app::App| {
                    if let Some(main) = app.main_mut() {
                        main.show_more_cells(&of);
                    }
                }),
        )
    });
    col()
        .key("notebook")
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .child(
            col()
                .key(format!("notebook-cells:{path}"))
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .px(16.0)
                        .py(12.0)
                        .gap(16.0)
                        .children(drawn)
                        .children(empty)
                        .children(more),
                ),
        )
}

fn said(look: &Look, words: &'static str) -> El {
    col()
        .key("notebook")
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn cell(
    look: &Look,
    main: &Main,
    read: &Read,
    path: &str,
    at: usize,
    cell: &Cell,
    language: &str,
) -> El {
    let number = at + 1;
    let kind = match cell.kind {
        Kind::Code => language,
        Kind::Markdown => "markdown",
        Kind::Raw => "raw",
    };
    let key = format!("notebook-cell:{path}:{at}");
    let source = match cell.kind {
        Kind::Markdown => Some(
            col()
                .px(12.0)
                .py(8.0)
                .child(prose(look, &key, &cell.source)),
        ),
        _ if cell.source.trim().is_empty() => None,
        _ => {
            // As the language of a fence these draw something other than the source.
            let drawn = ["mermaid", "diff", "patch", "math"]
                .iter()
                .any(|one| language.eq_ignore_ascii_case(one));
            let language = if cell.kind == Kind::Code && !drawn {
                language
            } else {
                ""
            };
            let block = fenced(&cell.source, language);
            let source = col()
                .key(format!("{key}:scroll"))
                .max_h(SOURCE)
                .scroll(ScrollSpec::default())
                .px(8.0)
                .child(code(look, main, &key, &block));
            Some(source)
        }
    };
    let outputs = cell.outputs.iter().enumerate().map(|(index, output)| {
        let one = match output {
            Output::Text(words) => text(words.strip_suffix('\n').unwrap_or(words).to_owned())
                .font(TINY.mono())
                .color(look.text)
                .selectable(true)
                .wrap(),
            Output::Image(_) => picture(look, main, read, at, index, number),
            Output::Html => text("HTML output is not shown. Source has it as it was saved.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        };
        col()
            .border(1.0, look.line)
            .child(col().padding(12.0).child(one))
    });
    col()
        .key(key.clone())
        .role("group")
        .label(format!("Cell {number}"))
        .radius(6.0)
        .border(1.0, look.line)
        .child(
            col().px(12.0).py(6.0).fill(look.hover).child(
                text(format!("{kind} · {number}"))
                    .font(TINY)
                    .color(look.muted),
            ),
        )
        .children(source)
        .children(outputs)
}

fn picture(look: &Look, main: &Main, read: &Read, cell: usize, output: usize, number: usize) -> El {
    let (image, (width, height)) = match main.notebook_picture(read, cell, output) {
        Drawn::Ready(image, size) => (Some(image), size),
        Drawn::Waiting(size) => (None, size),
        Drawn::Not => {
            return text("This picture cannot be shown.")
                .font(TINY)
                .color(look.muted);
        }
    };
    #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (PICTURE.0 / width).min(PICTURE.1 / height).min(1.0);
    let room = el()
        .role("img")
        .label(format!("Cell {number} output"))
        .size(width * scale, height * scale)
        .max_w_full();
    match image {
        Some(image) => room.pixels_fit(image.pixels(), SurfaceFit::Fit),
        None => room,
    }
}

/// A Markdown cell: nothing is fetched for it, and it has no links.
fn prose(look: &Look, key: &str, words: &str) -> El {
    let words = markdown::masked(words);
    look.typeset(tables::markdown(&words, false), &words)
        .key(format!("{key}:words"))
        // The web app renders a saved file's Markdown inert: a link is its words, with no icon.
        .link_targets(|_| false)
        .style(look.markdown.clone())
        .selectable(true)
        .build(&look.kit)
}

/// The source of a cell as a block of code, coloured and with its copy button.
fn code(look: &Look, main: &Main, key: &str, block: &str) -> El {
    let key = format!("{key}:source");
    let page = look
        .typeset(tables::markdown(block, false), block)
        .key(key.clone())
        .style(look.markdown.clone())
        .selectable(true);
    code_blocks_view::frames(page, look, &key, block, false, &main.code_blocks).build(&look.kit)
}

/// `source` in a fence that no line of it can close.
fn fenced(source: &str, language: &str) -> String {
    let longest = source
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}{language}\n{source}\n{fence}")
}
