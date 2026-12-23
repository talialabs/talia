//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: what is drawn.

use rune::{
    Color, El, KeyEvent, MagnifyEvent, ScrollSpec, SurfaceFit, Tx, col, el, icon, row, text,
};
use rune_kit::{Button, ButtonVariant, CodeEditor, Markdown};
use talia_native_client::file_tools::{self, Form, markdown};

use crate::app::browse::file::Find;
use crate::app::conversation::Opened;
use crate::app::file_tools::{Disk, Editing, MAX_ZOOM, MIN_ZOOM, Picture, Shown, Unsaved};
use crate::app::notices::Notice;
use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::diff_stat::grouped;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::{code_blocks_view, icons, keys};

mod table;

/// The room a picture is fitted into.
const AREA: &str = "picture-area";
/// What scrolls the editor.
pub const SCROLL: &str = "file-editor";
/// The height of a line of it.
pub const LINE: f32 = 18.0;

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

/// What the File tab holds when it is not the listing of the file's lines.
pub fn body(app: &App, main: &Main, path: &str, dark: bool) -> Option<El> {
    let look = app.look(dark);
    let editing = main.editing(path);
    match file_tools::form(path) {
        Form::Picture => Some(picture(look, main, path)),
        // A file that is edited is rendered from the editor's text: what is typed and not written
        // yet is in it.
        Form::Markdown if main.renders_markdown(path) => {
            if let Some(editing) = editing {
                let page = rendered(look, main, path, &editing.edit.text, false, true);
                return Some(asked(look, path, editing, page));
            }
            match main.opened_file(path)? {
                Opened::Ready {
                    text, truncated, ..
                } => Some(rendered(look, main, path, text, *truncated, false)),
                _ => None,
            }
        }
        Form::Table if main.renders_table(path) => {
            if let Some(editing) = editing {
                let table = table::view(app, main, path, &editing.edit.text, true, dark);
                return Some(asked(look, path, editing, table));
            }
            match main.opened_file(path)? {
                Opened::Ready {
                    text, truncated, ..
                } => Some(table::view(app, main, path, text, !truncated, dark)),
                _ => None,
            }
        }
        _ => editing.map(|editing| asked(look, path, editing, editor(look, main, path, editing))),
    }
}

/// A mark on the tab of a file that has something not written yet.
pub fn mark(look: &Look, main: &Main, surface: &Surface) -> Option<El> {
    let Surface::File(path) = surface else {
        return None;
    };
    main.editing(path).filter(|one| one.is_unsaved())?;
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
    let title = "Quit and lose changes?";
    let button = |key: &'static str, words: &str, variant, press: fn(&mut App, &mut Tx)| {
        Button::new(words)
            .variant(variant)
            .on_press(press)
            .build(&look.kit)
            .key(key)
            .press_on_return()
    };
    let card = col()
        .key("quit-files")
        .role("alertdialog")
        .label(title)
        .w(420.0)
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(false, |app: &mut App| app.stay())
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(text(said).font(SMALL.lh(18.0)).color(look.muted).wrap())
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(
                    button("quit-stay", "Stay", ButtonVariant::Neutral, |app, _| {
                        app.stay();
                    })
                    .autofocus(),
                )
                .child(button(
                    "quit-lose",
                    "Quit and lose the changes",
                    ButtonVariant::Danger,
                    App::quit_anyway,
                )),
        );
    Some(
        col()
            .key("quit-question")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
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

/// The text, to be changed.
fn editor(look: &Look, main: &Main, path: &str, editing: &Editing) -> El {
    let wrapped = !main.browse.file.unwrapped;
    let found = main.file_find(path).map(Find::spans);
    let lit = { found.into_iter().flatten() }
        .map(|(range, current)| look.kit.find_highlight(range, current));
    let (of, typed, saved) = (path.to_owned(), path.to_owned(), path.to_owned());
    let name = path.rsplit('/').next().unwrap_or(path);
    let language = name.rsplit_once('.').map_or(name, |(_, ending)| ending);
    let field = CodeEditor::new(&editing.edit)
        .key("editor")
        .label(path)
        .language(language)
        .style(SMALL.mono().lh(LINE))
        .plain()
        .internal_scroll(false)
        .wrap_anywhere(wrapped)
        .syntax_theme(look.syntax_theme())
        .text_highlights(lit)
        .layout_handle(&editing.layout)
        .use_tabs(editing.indents_with_tabs())
        .on_edit_opt(move |app: &mut App| app.main_mut().and_then(|main| main.file_editor_mut(&of)))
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
        .build(&look.kit);
    let room = col().key(SCROLL).grow(1.0).min_h(0.0);
    let room = if wrapped {
        room.scroll(ScrollSpec::default())
    } else {
        room.scroll_xy()
    };
    room.child(field)
}

/// The file in the editor under the question that waits, if one does.
fn asked(look: &Look, path: &str, editing: &Editing, below: El) -> El {
    col()
        .key("edited")
        .grow(1.0)
        .min_h(0.0)
        .children(editing.conflict().map(|found| question(look, path, found)))
        .child(below)
}

fn question(look: &Look, path: &str, found: &Disk) -> El {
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
    col()
        .key("conflict")
        .role("alert")
        .label(words.clone())
        .px(12.0)
        .py(8.0)
        .gap(6.0)
        .fill(look.hover)
        .child(text(words).font(SMALL).color(look.text).wrap())
        .child(
            row()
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
        let path = path.to_owned();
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
                    act(main, &path);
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
            |main, path| main.zoom_picture(path, 1.0 / 1.25),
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
            |main, path| main.zoom_picture(path, 1.25),
        ))
        .child(button(
            "zoom-fit",
            "Fit image",
            sign(&icons::SCAN),
            shown.zoom.is_none(),
            false,
            |main, path| main.set_picture_zoom(path, None),
        ))
        .child(button(
            "zoom-actual",
            "Actual image size",
            actual,
            shown.zoom == Some(1.0),
            false,
            |main, path| main.set_picture_zoom(path, Some(1.0)),
        ))
}

/// The picture in the middle of a room that scrolls both ways when it is larger.
fn drawn(path: &str, shown: &Shown) -> El {
    let (width, height) = shown.natural;
    let scale = shown.scale();
    let (measured, pinched) = (path.to_owned(), path.to_owned());
    let picture = el()
        .key("picture")
        .role("img")
        .label(path)
        .size(width * scale, height * scale)
        .pixels_fit(&shown.pixels, SurfaceFit::Fill);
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
    let page = Markdown::new(&*words)
        .key(key.clone())
        .style(look.markdown.clone())
        .selectable(true)
        .images(move |src| pictures.get(src).cloned())
        .on_link_tx(move |app: &mut App, url: &str, tx: &mut Tx| {
            let web = url.starts_with("http://") || url.starts_with("https://");
            let opened = web && tx.open_url(url).is_ok();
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
