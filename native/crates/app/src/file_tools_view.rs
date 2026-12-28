//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: what is drawn.

use std::ops::Range;

use rune::{
    Color, Cursor, El, KeyEvent, LineFill, MagnifyEvent, ScrollSpec, SurfaceFit, Tx, col, el, icon,
    row, text,
};
use rune_kit::{CodeEditor, GutterEvent, GutterLineFill, GutterPhase};
use talia_native_client::file_tools::diff::{Difference, Row, Side};
use talia_native_client::file_tools::notebook::MAX_BYTES;
use talia_native_client::file_tools::text::for_editor;
use talia_native_client::file_tools::{self, Form, Viewer, markdown};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::browse::file::Find;
use crate::app::companions::Held;
use crate::app::conversation::Opened;
use crate::app::file_tools::whole::{Whole, Why};
use crate::app::file_tools::{Disk, Editing, Key, MAX_ZOOM, MIN_ZOOM, Picture, Shown, Unsaved};
use crate::app::notices::Notice;
use crate::app::right::Surface;
use crate::app::{App, Main, Parting};
use crate::broadcast_view;
use crate::diff_stat::grouped;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::tables;
use crate::{
    browse_view, code_blocks_view, diff_comments, icons, keys, pane_view, tab_player_view,
};

mod archive;
mod book;
mod font;
mod notebook;
mod page;
mod sheets;
mod sqlite;
mod table;

/// The room a picture is fitted into.
const AREA: &str = "picture-area";
/// What scrolls the editor.
const SCROLL: &str = "file-editor";
/// Where that is in its pane.
pub const SCROLL_PATH: &str = "panel/file-preview/edited/file-editor";
/// The letters of a line of a difference that are drawn.
const DRAWN: usize = 2_000;

/// What stands behind the path in the head of the File tab: the choice between the rendered form
/// and the source.
pub fn head(look: &Look, main: &Main, path: &str) -> Vec<El> {
    let (rendered, words, labels) = match file_tools::form(path) {
        Form::Markdown => (
            main.renders_markdown(path),
            "Preview",
            ["Show rendered markdown", "Show markdown source"],
        ),
        Form::Table => (
            main.renders_table(path),
            "Table",
            ["Show table", "Show source"],
        ),
        Form::Page => (
            main.renders_page(path),
            "Preview",
            ["Show rendered page", "Show HTML source"],
        ),
        Form::Notebook => (
            main.renders_notebook(path),
            "Preview",
            ["Show notebook preview", "Show notebook source"],
        ),
        Form::Picture | Form::Text => return Vec::new(),
    };
    vec![views(look, path, rendered, words, labels)]
}

/// The two ways of looking at a file, one of which is on.
fn views(
    look: &Look,
    path: &str,
    rendered: bool,
    name: &'static str,
    labels: [&'static str; 2],
) -> El {
    let choice = |id: &'static str, words: &'static str, label: &'static str, on: bool| {
        let path = path.to_owned();
        let one = row()
            .key(id)
            .role("button")
            .focusable(true)
            .label(label)
            .checked(on)
            .h(22.0)
            .px(8.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.set_rendered(&path, id == "view-rendered");
                }
            })
            .child(
                text(words)
                    .font(TINY)
                    .color(if on { look.text } else { look.muted }),
            );
        if on { one.fill(look.hover) } else { one }
    };
    let [show, source] = labels;
    row()
        .key("file-view")
        .role("group")
        .label("File view")
        .gap(2.0)
        .child(choice("view-rendered", name, show, rendered))
        .child(choice("view-source", "Source", source, !rendered))
}

/// The file `name` of `key` in the viewer that shows such a file: a folder and a path in it, or a
/// file of a message (`attachment_key`).
pub(crate) fn viewer(app: &App, main: &Main, key: &Key, name: &str, dark: bool) -> Option<El> {
    Some(match file_tools::viewer(name)? {
        Viewer::Archive => archive::view(app, main, key, dark),
        Viewer::Book => book::view(app.look(dark), main, key, dark),
        Viewer::Database => sqlite::view(app, main, key, dark),
        Viewer::Font => font::view(app.look(dark), main, key),
        Viewer::Workbook => sheets::view(app, main, key, dark),
        Viewer::Document | Viewer::Slides => crate::pdf_view::view(app, main, &key.1, name, dark),
    })
}

/// What the File tab holds when it is not the listing of the file's lines.
pub fn body(app: &App, main: &Main, path: &str, dark: bool) -> Option<El> {
    let look = app.look(dark);
    let editing = main.editing(path);
    if talia_native_client::pdf::is_pdf(path) {
        return Some(crate::pdf_view::view(app, main, path, path, dark));
    }
    let key = main.key_of(path).unwrap_or_default();
    if let Some(viewer) = viewer(app, main, &key, path, dark) {
        return Some(viewer);
    }
    if let Some(player) = tab_player_view::of_file(look, main, path) {
        return Some(player);
    }
    match file_tools::form(path) {
        Form::Picture => Some(picture(look, main, path)),
        // A file that is edited is rendered from the editor's text: what is typed and not written
        // yet is in it.
        Form::Markdown if main.renders_markdown(path) => {
            if let Some(editing) = editing {
                let writes = !main.files_read_only();
                let page = rendered(look, main, path, &editing.edit.text, false, writes);
                return Some(asked(look, main, path, editing, page));
            }
            match main.opened_file(path)? {
                Opened::Ready {
                    text, truncated, ..
                } => Some(rendered(look, main, path, text, *truncated, false)),
                _ => None,
            }
        }
        Form::Page if main.renders_page(path) => {
            let page = page::view(look, main, path, dark);
            Some(match editing {
                Some(editing) => asked(look, main, path, editing, page),
                None => page,
            })
        }
        Form::Table if main.renders_table(path) => {
            if let Some(editing) = editing {
                let writes = !main.files_read_only();
                let table = table::view(app, main, path, &editing.edit.text, writes, dark);
                return Some(asked(look, main, path, editing, table));
            }
            match main.opened_file(path)? {
                Opened::Ready {
                    text, truncated, ..
                } => Some(table::view(app, main, path, text, !truncated, dark)),
                _ => None,
            }
        }
        Form::Notebook if main.renders_notebook(path) => {
            if let Some(editing) = editing {
                let read = main.notebook_of(path, &editing.edit.text);
                let book = notebook::view(look, main, path, &read);
                return Some(asked(look, main, path, editing, book));
            }
            match main.opened_file(path)? {
                Opened::Ready {
                    text,
                    truncated: false,
                    ..
                } => Some(notebook::view(
                    look,
                    main,
                    path,
                    &main.notebook_of(path, text),
                )),
                Opened::Ready { .. } => Some(whole_notebook(look, main, path)),
                _ => None,
            }
        }
        _ => editing.map(|editing| {
            let below = editor(look, main, path, editing, dark);
            asked(look, main, path, editing, below)
        }),
    }
}

/// A notebook too large for the read of a text file, from the whole of it.
fn whole_notebook(look: &Look, main: &Main, path: &str) -> El {
    let said = match main.whole_of(path) {
        Some(Whole::Got { text, .. }) if text.len() <= MAX_BYTES => {
            return notebook::view(look, main, path, &main.notebook_of(path, text));
        }
        Some(Whole::Got { .. } | Whole::Failed(Why::TooLarge)) => {
            "This notebook is too large to preview. Save it to read it in another app."
        }
        Some(Whole::Failed(Why::Refused)) => "Unable to read this notebook.",
        None if main.whole_is_lost(path) => "Unable to read this notebook.",
        None => "Loading...",
    };
    said_of_notebook(look, said)
}

/// Why a notebook is not there, or that it is on its way.
fn said_of_notebook(look: &Look, words: &str) -> El {
    said(look, words).key("notebook")
}

/// A mark on the tab of a file that has something not written yet.
pub fn mark(look: &Look, main: &Main, held: &Held) -> Option<El> {
    let Surface::File(path) = &held.surface else {
        return None;
    };
    if !main.is_file_unsaved(&held.thread, path) {
        return None;
    }
    Some(
        el().key("unsaved")
            .role("img")
            .label("Not saved yet")
            .size(6.0, 6.0)
            .radius(3.0)
            .fill(look.muted),
    )
}

/// Asked when the app is to quit and something typed could not be written.
pub fn quit_dialog(app: &App, dark: bool) -> Option<El> {
    let files = app.quit_question()?;
    let look = &app.look(dark);
    let names: Vec<String> = files.iter().map(named).collect();
    let said = format!("Not saved yet:\n{}", names.join("\n"));
    let (title, lose) = match app.leaving()? {
        Parting::Quit => ("Quit and lose changes?", "Quit and lose the changes"),
        Parting::Close => ("Close and lose changes?", "Close and lose the changes"),
    };
    let button = |key: &'static str, words: &str, variant, press: fn(&mut App, &mut Tx)| {
        Button::new(words)
            .variant(variant)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(press)
            .key(key)
            .press_on_return()
    };
    let card = col()
        .key("quit-files")
        .role("alertdialog")
        .label(title)
        .w(420.0)
        .max_w_full()
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal_tx(false, |app: &mut App, tx: &mut Tx| app.stay(tx))
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(text(said).font(SMALL.lh(18.0)).color(look.muted).wrap())
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(
                    button("quit-stay", "Stay", Variant::Secondary, |app, tx| {
                        app.stay(tx);
                    })
                    .autofocus(),
                )
                .child(button(
                    "quit-lose",
                    lose,
                    Variant::DestructiveOutline,
                    App::quit_anyway,
                )),
        );
    Some(
        col()
            .key("quit-question")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .px(16.0)
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}

/// A file as a question names it.
pub(crate) fn named(file: &Unsaved) -> String {
    match &file.elsewhere {
        Some(server) if !server.is_empty() => format!("{} (on {server})", file.path),
        _ => file.path.clone(),
    }
}

/// The line `number` of a text, or its last one: its place and its bytes with the break.
fn line_of(text: &str, number: u32) -> (usize, Range<usize>) {
    let wanted = number.saturating_sub(1) as usize;
    let mut start = 0;
    let mut at = 0;
    while at < wanted
        && let Some(end) = text[start..].find('\n')
    {
        start += end + 1;
        at += 1;
    }
    let end = text[start..]
        .find('\n')
        .map_or(text.len(), |end| start + end + 1);
    (at, start..end)
}

/// The text, to be changed.
fn editor(look: &Look, main: &Main, path: &str, editing: &Editing, dark: bool) -> El {
    let wrapped = !main.browse.file.unwrapped;
    let found = main.file_find(path).map(Find::spans);
    let lit = { found.into_iter().flatten() }
        .map(|(range, current)| look.kit.find_highlight(range, current));
    let (typed, saved) = (path.to_owned(), path.to_owned());
    let of = (main.project_folder().unwrap_or_default(), path.to_owned());
    let noted = path.to_owned();
    let name = path.rsplit('/').next().unwrap_or(path);
    let language = name.rsplit_once('.').map_or(name, |(_, ending)| ending);
    let pane = main.pane();
    let pointed = { main.opened_line(path) }.map(|line| line_of(&editing.edit.text, line));
    let marks = browse_view::marks(look, dark);
    let (over, here) = (path.to_owned(), main.pane_key());
    let mut field = CodeEditor::new(&editing.edit)
        .key("editor")
        .label(path)
        .language(language)
        .style(look.code_font)
        .plain()
        .internal_scroll(false)
        .wrap_anywhere(wrapped)
        .syntax_theme(look.syntax_theme())
        .text_highlights(lit)
        .layout_handle(&editing.layout)
        .use_tabs(editing.indents_with_tabs())
        .read_only(main.files_read_only())
        // A press or a drag over the line numbers comments on those lines; with Shift, the
        // comment being written reaches to the line pressed.
        .on_gutter_press(move |app: &mut App, event: GutterEvent, tx: &mut Tx| {
            if event.phase == GutterPhase::Up
                && let Some(main) = app.main_mut()
                && (main.writing_line_comment().is_none() || event.mods.shift)
            {
                let number = |line: usize| u32::try_from(line + 1).unwrap_or(u32::MAX);
                let (from, to) = (number(event.anchor_line), number(event.line));
                if main.writing_line_comment().is_none() {
                    main.start_file_comment(&noted, from, to);
                } else {
                    main.widen_file_comment(&noted, to);
                }
                pane_view::focus(main, tx, diff_comments::FIELD);
            }
            // The editor selects the lines itself.
            false
        })
        .on_edit(move |app: &mut App| app.field_of(pane, |main| main.file_editor_of(&of)))
        .on_change(move |app: &mut App, tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.file_typed(&typed, now, tx);
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let save = event.mods.cmd && keys::letter(event) == Some('s');
            if let (true, Some(main)) = (save, app.main_mut()) {
                main.write_file_now(&saved);
            }
            save
        })
        .line_fills(pointed.clone().map(|(_, range)| {
            let line = LineFill::new(range.start, range.end);
            line.bg(marks.0).radius(0.0)
        }))
        .gutter_line_fills(pointed.map(|(line, _)| GutterLineFill::line(line).bg(marks.1)))
        .on_line_hover(move |app: &mut App, line: Option<usize>, tx: &mut Tx| {
            let main = app.main_mut();
            if !main.is_some_and(|main| main.point_at_line(&here, &over, line)) {
                tx.live_only();
            }
        });
    if let Some(line) = main.line_to_comment(path) {
        field = field.line_button(line, diff_comments::plus(look, path, line));
    }
    for room in main.comment_rooms(path) {
        let card = diff_comments::in_room(look, main, &room);
        field = field.line_room(room.line, room.height, card);
    }
    let field = field.build(&look.kit).data(broadcast_view::Mask::Written);
    let wide = main.pane_key();
    let room = col().key(SCROLL).grow(1.0).min_h(0.0).on_layout_tx(
        move |app: &mut App, [_, _, width, _], tx: &mut Tx| {
            if !{ app.main_mut() }.is_some_and(|main| main.measured(&wide, width)) {
                tx.live_only();
            }
        },
    );
    let room = if wrapped {
        room.scroll(ScrollSpec::default())
    } else {
        room.scroll_xy()
    };
    room.child(field)
}

/// The file in the editor under the question that waits, if one does.
fn asked(look: &Look, main: &Main, path: &str, editing: &Editing, below: El) -> El {
    let question = editing.conflict().map(|found| {
        let between = match found {
            Disk::Changed(disk) => {
                let theirs = for_editor(disk);
                Some(main.file_difference(&theirs, &editing.edit.text))
            }
            Disk::Large | Disk::Unreadable(_) => None,
        };
        question(look, path, found, between.as_deref())
    });
    // As the web app says above a file that this session may not save.
    let read_only = main.files_read_only().then(|| {
        col().key("read-only").px(12.0).py(4.0).child(
            text("Read-only connection. Unsaved edits are kept until write access returns.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
    });
    col()
        .key("edited")
        .grow(1.0)
        .min_h(0.0)
        .children(read_only)
        .children(question)
        .child(below)
}

/// Both texts where they differ: the file's lines with "\u{2212}", the person's with "+".
fn difference(look: &Look, between: &Difference) -> El {
    let note = |key: String, words: String| {
        col()
            .key(key)
            .px(6.0)
            .child(text(words).font(TINY).color(look.muted).wrap())
    };
    let rows = between.rows.iter().enumerate().map(|(at, one)| match one {
        Row::Gap(count) => {
            let plural = if *count == 1 { "" } else { "s" };
            note(
                format!("d{at}"),
                format!("\u{2026} {count} equal line{plural}"),
            )
        }
        Row::Line(side, line) => {
            let (mark, ink, whose) = match side {
                Side::Both => (" ", look.muted, "Both"),
                Side::Theirs => ("\u{2212}", look.removed, "The file\u{2019}s"),
                Side::Mine => ("+", look.added, "Yours"),
            };
            let shown: String = line.chars().take(DRAWN).collect();
            let words = text(shown.clone())
                .font(TINY.mono())
                .color(look.text)
                .wrap();
            let one = row()
                .key(format!("d{at}"))
                .role("listitem")
                .label(format!("{whose}: {shown}"))
                .px(6.0)
                .gap(6.0)
                .child(text(mark).font(TINY.mono()).color(ink).w(8.0))
                .child(words.grow(1.0).min_w(0.0));
            if *side == Side::Both {
                one
            } else {
                one.fill(ink.alpha(0.14))
            }
        }
    });
    let more = (between.more > 0).then(|| {
        let words = format!("\u{2026} and {} changed lines more", between.more);
        note("more".to_owned(), words)
    });
    let same = between.rows.is_empty().then(|| {
        note(
            "same".to_owned(),
            "They differ only in line breaks.".to_owned(),
        )
    });
    col()
        .key("difference")
        .role("list")
        .label("How the two differ")
        .max_h(200.0)
        .scroll(ScrollSpec::default())
        .fill(look.strip)
        .radius(6.0)
        .py(4.0)
        .children(rows)
        .children(more)
        .children(same)
}

fn question(look: &Look, path: &str, found: &Disk, between: Option<&Difference>) -> El {
    let (words, give_up) = match found {
        Disk::Changed(_) => (
            "This file changed on disk since you started typing. Nothing was written.".to_owned(),
            "Take the file\u{2019}s",
        ),
        Disk::Large => (
            "The file on disk has grown too large to compare. Nothing was written.".to_owned(),
            "Take the file\u{2019}s",
        ),
        Disk::Unreadable(reason) => (
            format!("The file on disk cannot be read, so nothing was written. {reason}"),
            "Discard mine",
        ),
    };
    let button = |id: &'static str, words: &'static str, act: fn(&mut Main, &str)| {
        let path = path.to_owned();
        row()
            .key(id)
            .role("button")
            .focusable(true)
            .label(words)
            .h(24.0)
            .px(10.0)
            .radius(6.0)
            .items_center()
            .fill(look.strip)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    act(main, &path);
                }
            })
            .child(text(words).font(TINY).color(look.text))
    };
    let legend = between.map(|_| {
        text("\u{2212} the file on disk, + yours")
            .font(TINY)
            .color(look.muted)
    });
    col()
        .key("conflict")
        .role("alert")
        .label(words.clone())
        .px(12.0)
        .py(8.0)
        .gap(6.0)
        .fill(look.hover)
        .child(text(words).font(SMALL).color(look.text).wrap())
        .children(legend)
        .children(between.map(|between| difference(look, between)))
        .child(
            row()
                .key("choices")
                .gap(8.0)
                .child(button("keep-mine", "Keep mine", Main::keep_my_file))
                .child(button("take-theirs", give_up, Main::take_disk_file)),
        )
}

fn said(look: &Look, words: &str) -> El {
    col()
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn picture(look: &Look, main: &Main, path: &str) -> El {
    match main.file_picture(path) {
        Some(Picture::Ready(shown)) => col()
            .grow(1.0)
            .min_h(0.0)
            .child(zoom_bar(look, path, shown))
            .child(drawn(path, shown)),
        Some(Picture::Failed) => said(look, "Unable to load image."),
        _ => said(look, "Loading image\u{2026}"),
    }
}

/// The picture's own size, and how large it is shown.
fn zoom_bar(look: &Look, path: &str, shown: &Shown) -> El {
    let (width, height) = shown.natural;
    let scale = shown.scale();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "sizes and shares of pictures"
    )]
    let (width, height, percent) = (width as u64, height as u64, (scale * 100.0).round() as u64);
    let size = format!("{} \u{d7} {}", grouped(width), grouped(height));
    let button = |id: &'static str,
                  label: &'static str,
                  sign: El,
                  on: bool,
                  disabled: bool,
                  act: fn(&mut Main, &str)| {
        let of = path.to_owned();
        let one = el()
            .key(id)
            .role("button")
            .label(label)
            .checked(on)
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .child(sign);
        if disabled {
            return one.aria_disabled(true).opacity(0.4);
        }
        let one = if on { one.fill(look.hover) } else { one };
        one.focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    act(main, &of);
                }
            })
    };
    let sign = |of| icon(of, 14.0).color(look.muted);
    let actual = text("1:1").font(TINY).color(look.muted);
    row()
        .key("zoom")
        .h(36.0)
        .px(12.0)
        .gap(4.0)
        .items_center()
        .child(text(size).font(TINY).color(look.muted).grow(1.0).truncate())
        .child(button(
            "zoom-out",
            "Zoom out",
            sign(&icons::MINUS),
            false,
            scale <= MIN_ZOOM,
            |main, of| main.zoom_picture(of, 1.0 / 1.25),
        ))
        .child(
            row()
                .w(44.0)
                .justify_center()
                .child(text(format!("{percent}%")).font(TINY).color(look.muted)),
        )
        .child(button(
            "zoom-in",
            "Zoom in",
            sign(&icons::PLUS),
            false,
            scale >= MAX_ZOOM,
            |main, of| main.zoom_picture(of, 1.25),
        ))
        .child(button(
            "zoom-fit",
            "Fit image",
            sign(&icons::SCAN),
            shown.zoom.is_none(),
            false,
            |main, of| main.set_picture_zoom(of, None),
        ))
        .child(button(
            "zoom-actual",
            "Actual image size",
            actual,
            shown.zoom == Some(1.0),
            false,
            |main, of| main.set_picture_zoom(of, Some(1.0)),
        ))
}

/// The picture in the middle of a room that scrolls both ways when it is larger. A press on it
/// opens it over the window.
fn drawn(path: &str, shown: &Shown) -> El {
    let (width, height) = shown.natural;
    let scale = shown.scale();
    let (measured, pinched, opened) = (path.to_owned(), path.to_owned(), path.to_owned());
    let name = path.rsplit('/').next().unwrap_or(path);
    let picture = el()
        .key("picture")
        .role("button")
        .focusable(true)
        .label(format!("Zoom {name}"))
        .cursor(Cursor::ZoomIn)
        .size(width * scale, height * scale)
        .pixels_fit(shown.moving_or_still(), SurfaceFit::Fill)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_file_picture(&opened);
            }
        });
    col()
        .key(AREA)
        .grow(1.0)
        .min_h(0.0)
        .scroll_xy()
        .on_layout(move |app: &mut App, [_, _, width, height]| {
            if let Some(main) = app.main_mut() {
                main.picture_area(&measured, width, height);
            }
        })
        .on_magnify(move |app: &mut App, event: MagnifyEvent, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.zoom_picture(&pinched, 1.0 + event.delta);
            }
            true
        })
        .child(
            col()
                .min_w(width * scale + 32.0)
                .w_full()
                .min_h(height * scale + 32.0)
                .grow(1.0)
                .h_full()
                .center()
                .padding(16.0)
                .child(picture),
        )
}

/// A Markdown file as a page. The boxes of one that can be `changed` are pressed.
fn rendered(
    look: &Look,
    main: &Main,
    path: &str,
    words: &str,
    truncated: bool,
    changed: bool,
) -> El {
    let key = format!("file-markdown:{path}");
    let words = markdown::masked(words);
    let from = path.to_owned();
    let pictures = main.page_pictures(path, &words);
    let page = look
        .typeset(tables::markdown(&words, false), &words)
        .key(key.clone())
        .style(look.markdown.clone())
        .selectable(true)
        .images(move |src| pictures.get(src).cloned())
        .on_link_tx(move |app: &mut App, url: &str, tx: &mut Tx| {
            let web = url.starts_with("http://") || url.starts_with("https://");
            let opened = web && crate::links_view::open_web(app, url, tx);
            if let (false, Some(main)) = (opened, app.main_mut())
                && (web || !main.open_file_link(url, &from))
            {
                main.notify(Notice::error("This link cannot be opened here").text(url));
            }
        });
    let page = if changed {
        let of = path.to_owned();
        page.on_task_tx(
            move |app: &mut App, _: &str, at: usize, checked: bool, tx: &mut Tx| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.tick_task(&of, at, checked, now, tx);
                }
            },
        )
    } else {
        page
    };
    let page = code_blocks_view::frames(page, look, &key, &words, false, &main.code_blocks)
        .build(&look.kit);
    let note = truncated.then(|| {
        text("The file is large. Only its beginning is shown.")
            .font(TINY)
            .color(look.muted)
    });
    col()
        .key("rendered")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(col().px(16.0).py(8.0).gap(8.0).children(note).child(page))
}
