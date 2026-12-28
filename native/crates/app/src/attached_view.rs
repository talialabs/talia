//! The tab of a file that came with a message.

use std::sync::Arc;

use rune::{El, GrowthSpec, ScrollSpec, SurfaceFit, Tx, col, el, icon, row, text};
use talia_native_client::attached::bytes;
use talia_native_client::file_tools::sqlite::is_sqlite;

use crate::app::attached_file::{Opened, Shape};
use crate::app::{App, Main};
use crate::broadcast_view;
use crate::file_tools_view::sqlite;
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::select_all::SelectAll as _;
use crate::tables;
use crate::{no_preview_view, tab_player_view};

const LINE: f32 = 18.0;

pub fn view(app: &App, main: &Main, dark: bool, id: &str, name: &str) -> El {
    let look = app.look(dark);
    let opened = main.opened_attachment(id);
    let player = tab_player_view::of_attachment(look, main, id, name);
    // A database is read and drawn as the File tab does it.
    let database = is_sqlite(name).then(|| (String::new(), id.to_owned()));
    let size = match (opened, &database) {
        (Some(Opened::Ready { bytes: file, .. }), _) => bytes(file.len() as u64),
        (_, Some(key)) => main.sqlite_size(key).map(bytes).unwrap_or_default(),
        _ => String::new(),
    };
    let head = row()
        .key("attachment-head")
        .h(36.0)
        .px(12.0)
        .gap(4.0)
        .items_center()
        .child(text("Attachment").font(TINY).color(look.muted))
        .child(text("\u{203a}").font(TINY).color(look.muted))
        .child(text(name).font(TINY).color(look.text).truncate().min_w(0.0))
        .child(text(size).font(TINY).color(look.muted))
        .child(el().grow(1.0))
        .children(if player.is_some() || database.is_some() {
            saves(app, look, id, name).into_iter().collect()
        } else {
            buttons(app, look, id, name, opened)
        });
    let player = player.or_else(|| {
        let key = database.as_ref()?;
        Some(sqlite::view(app, main, key, dark))
    });
    let (note, body) = match (player, opened) {
        (Some(player), _) => (None, player),
        (None, Some(Opened::Ready { bytes, shown })) => {
            shape(app, look, dark, id, name, bytes, shown)
        }
        (None, Some(Opened::Failed(why))) => (None, failed(look, id, why)),
        (None, _) => (None, said(look, "Loading...")),
    };
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .children(note)
        .child(body)
}

fn button(look: &Look, key: &str, label: &str, sign: &'static rune::Icon) -> El {
    el().key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(label.to_owned())
        .size(26.0, 26.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
}

fn buttons(app: &App, look: &Look, id: &str, name: &str, opened: Option<&Opened>) -> Vec<El> {
    let Some(Opened::Ready { bytes: file, shown }) = opened else {
        return Vec::new();
    };
    let mut buttons = Vec::new();
    if let Shape::Text {
        whole,
        truncated,
        markdown,
        source,
        ..
    } = shown
    {
        if *markdown {
            let words = if *source {
                "Show rendered Markdown"
            } else {
                "Show Markdown source"
            };
            let id = id.to_owned();
            buttons.push(
                button(look, "attachment-source", words, &icons::EYE).on_press(
                    move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.toggle_attachment_source(&id);
                        }
                    },
                ),
            );
        }
        let words = if *truncated {
            "Copy preview"
        } else {
            "Copy contents"
        };
        let whole = Arc::clone(whole);
        buttons.push(
            button(look, "attachment-copy", words, &icons::COPY)
                .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(whole.to_string())),
        );
    }
    if app.downloads.is_some() {
        let button = button(look, "attachment-save", "Save file", &icons::DOWNLOAD);
        buttons.push(button.on_press(keeps(name, file)));
    }
    buttons
}

/// Writes the file, which is here already, into the folder for downloads.
fn keeps(name: &str, file: &Arc<[u8]>) -> impl Fn(&mut App) + 'static {
    let (name, file) = (name.to_owned(), Arc::clone(file));
    move |app: &mut App| {
        let folder = app.downloads.clone();
        if let (Some(folder), Some(main)) = (folder, app.main_mut()) {
            main.save_attachment(folder, name.clone(), Arc::clone(&file));
        }
    }
}

/// "Save file" of what is got anew: only parts of what is played are here, and the bytes of a
/// database are its reader's.
fn saves(app: &App, look: &Look, id: &str, name: &str) -> Option<El> {
    app.downloads.as_ref()?;
    let (id, name) = (id.to_owned(), name.to_owned());
    let save = move |app: &mut App| {
        let folder = app.downloads.clone();
        if let (Some(folder), Some(main)) = (folder, app.main_mut()) {
            main.download_attachment(folder, &id, &name);
        }
    };
    let button = button(look, "attachment-save", "Save file", &icons::DOWNLOAD);
    Some(button.on_press(save))
}

/// The note above the body, and the body.
fn shape(
    app: &App,
    look: &Look,
    dark: bool,
    id: &str,
    name: &str,
    file: &Arc<[u8]>,
    shown: &Shape,
) -> (Option<El>, El) {
    match shown {
        Shape::Text {
            lines,
            whole,
            truncated,
            markdown,
            source,
        } => {
            let note = truncated.then(|| {
                col().px(12.0).pb(4.0).child(
                    text("Preview limited to the first 1 MB. Save the file to read it in full.")
                        .font(TINY)
                        .color(look.muted)
                        .wrap(),
                )
            });
            let body = if *markdown && !source {
                let drawn = tables::markdown(whole.as_ref(), false)
                    .key(format!("attachment:{id}"))
                    .style(look.markdown.clone())
                    .selectable(true);
                let drawn = look.typeset(drawn, whole.as_ref()).build(&look.kit);
                col()
                    .key("attachment-markdown")
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .child(col().px(16.0).py(12.0).child(drawn))
            } else {
                listing(app, dark, Arc::clone(lines))
            };
            (note, body)
        }
        Shape::Picture(picture) => {
            let body = col().grow(1.0).min_h(0.0).padding(12.0).child(
                el().w_full()
                    .h_full()
                    .role("img")
                    .label(name.to_owned())
                    .pixels_fit(picture.pixels(), SurfaceFit::Fit),
            );
            (None, body)
        }
        Shape::None => {
            let save = app.downloads.is_some().then(|| {
                let button = no_preview_view::download(look, name);
                button.on_press(keeps(name, file))
            });
            let body = no_preview_view::view(look, name, save.into_iter().collect());
            (None, body)
        }
    }
}

fn listing(app: &App, dark: bool, lines: Arc<[String]>) -> El {
    let digits = u8::try_from(lines.len().to_string().len()).unwrap_or(9);
    let gutter = f32::from(digits) * 8.0 + 12.0;
    let muted = app.look(dark).muted;
    let rows = col()
        .key("attachment-lines")
        .role("list")
        .w_full()
        .pb(12.0)
        .one_selection("attachment-lines")
        .growth(GrowthSpec::default())
        .virtual_rows(
            lines.len(),
            LINE,
            |_: &App, index| format!("line:{index}").into(),
            broadcast_view::rows(move |app: &App, index| {
                let Some(words) = lines.get(index) else {
                    return el();
                };
                let look = app.look(dark);
                row()
                    .min_h(LINE)
                    .px(8.0)
                    .gap(10.0)
                    .child(
                        row().w(gutter).justify_end().child(
                            text((index + 1).to_string())
                                .font(SMALL.mono().lh(LINE))
                                .color(muted),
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
                    )
            }),
        );
    col()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(rows)
}

fn said(look: &Look, words: &str) -> El {
    col()
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn failed(look: &Look, id: &str, why: &str) -> El {
    let id = id.to_owned();
    let retry = row()
        .key("attachment-retry")
        .role("button")
        .focusable(true)
        .label("Retry")
        .h(24.0)
        .px(8.0)
        .radius(6.0)
        .items_center()
        .hover_fill(look.hover)
        .child(text("Retry").font(SMALL).color(look.link))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.retry_attachment(&id);
            }
        });
    col()
        .grow(1.0)
        .center()
        .px(16.0)
        .gap(6.0)
        .role("alert")
        .child(text(why).font(SMALL).color(look.muted).wrap())
        .child(retry)
}
