//! An archive in the File tab (the folder view of `BinaryViewer.tsx`): what a folder of it
//! holds, and one file of it.

use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

use rune::{El, GrowthSpec, ScrollSpec, SurfaceFit, col, el, icon, row, text};
use talia_native_client::file_tools::archive::Row;
use talia_native_client::{approval_text, attached};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::file_tools::Key;
use crate::app::file_tools::archive::{Member, Shown};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY};
use crate::{broadcast_view, file_icons, icons};

/// A row of a folder, and a line of a text.
const ROW: f32 = 28.0;
const LINE: f32 = 18.0;
/// The columns of the size and the date.
const SIZE: f32 = 60.0;
const DATE: f32 = 72.0;
/// The letters of a line that are drawn, and how wide one is taken to be.
const DRAWN: usize = 2_000;
const LETTER: f32 = 7.0;

pub(super) fn view(app: &App, main: &Main, key: &Key, dark: bool) -> El {
    let look = app.look(dark);
    match main.archive_shown(key) {
        Shown::Loading => said(look, "Loading...".to_owned()),
        Shown::Failed(why) => {
            let of = key.clone();
            let again = Button::new("Try again")
                .variant(Variant::Outline)
                .size(Size::Xs)
                .build(look.paint())
                .key("archive-again")
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.archive_again(&of);
                    }
                });
            said(look, why.to_owned()).child(row().pt(8.0).child(again))
        }
        Shown::Refused(refused) => said(look, refused.to_string()),
        Shown::Open {
            folder,
            rows,
            member: None,
            guests,
        } => {
            let listed = Rc::clone(rows);
            let heading = match folder.trim_end_matches('/') {
                "" => Cow::Borrowed("Archive contents"),
                folder => drawn(folder, guests),
            };
            let count = match listed.len() {
                1 => "1 entry".to_owned(),
                count => format!("{count} entries"),
            };
            let up = (!folder.is_empty()).then(|| {
                let above = folder.trim_end_matches('/').rsplit_once('/');
                above.map_or_else(String::new, |(above, _)| format!("{above}/"))
            });
            let head = head(look, key, &heading, up, Some(count));
            let body = if listed.is_empty() {
                said(look, "This folder is empty.".to_owned())
            } else {
                list(app, main, key, (folder, guests), listed, dark)
            };
            whole(head, body)
        }
        Shown::Open {
            folder,
            member: Some((name, member)),
            guests,
            ..
        } => {
            let head = head(
                look,
                key,
                &drawn(name, guests),
                Some(folder.to_owned()),
                None,
            );
            let body = match member {
                Member::Text(lines, cut) => texts(app, name, Arc::clone(lines), *cut, dark),
                Member::Picture(image, (width, height)) => {
                    picture(look, &drawn(name, guests), image, (*width, *height))
                }
                Member::Not(why) => said(look, drawn(why, guests).into_owned()),
            };
            whole(head, body)
        }
    }
}

/// The words as they are, or a guest's with the name of each character that a screen would not draw.
fn drawn(words: &str, guests: bool) -> Cow<'_, str> {
    if guests {
        Cow::Owned(approval_text::named(words))
    } else {
        Cow::Borrowed(words)
    }
}

fn whole(head: El, body: El) -> El {
    col()
        .key("archive")
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .child(body)
}

fn said(look: &Look, words: String) -> El {
    col()
        .key("archive-said")
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

/// The way back, what is open and how much it holds. `up` is the folder that back leads to.
fn head(look: &Look, key: &Key, words: &str, up: Option<String>, count: Option<String>) -> El {
    let back = Button::new("Back")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .disabled(up.is_none())
        .build(look.paint())
        .key("archive-back");
    let back = match up {
        Some(up) => {
            let key = key.clone();
            back.on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_archive_folder(&key, up.clone());
                }
            })
        }
        None => back,
    };
    let words = text(words.to_owned())
        .font(SMALL)
        .color(look.text)
        .truncate()
        .min_w(0.0)
        .grow(1.0);
    let count = count.map(|count| text(count).font(TINY).color(look.muted));
    row()
        .key("archive-head")
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .child(back)
        .child(words)
        .children(count)
}

/// A row of the list: what stands in the column of the names, then the two others.
fn columns(look: &Look, name: impl IntoIterator<Item = El>, size: String, date: String) -> El {
    let cell = |words: String, width: f32| {
        let words = text(words).font(TINY).color(look.muted).truncate();
        row().w(width).justify_end().child(words)
    };
    row()
        .w_full()
        .h(ROW)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .items_center()
                .children(name),
        )
        .child(cell(size, SIZE))
        .child(cell(date, DATE))
}

/// The rows of `folder`, whose names are a guest's with `guests`.
fn list(
    app: &App,
    main: &Main,
    key: &Key,
    (folder, guests): (&str, bool),
    listed: Rc<Vec<Row>>,
    dark: bool,
) -> El {
    let look = app.look(dark);
    let titles = columns(
        look,
        [text("Name").font(TINY).color(look.muted)],
        "Size".to_owned(),
        "Modified".to_owned(),
    );
    let (of, under) = (key.clone(), folder.len());
    let count = listed.len();
    let lines = col()
        .key("archive-rows")
        .role("list")
        .label("Archive contents")
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            ROW,
            |_: &App, index| index.to_string().into(),
            broadcast_view::rows(move |app: &App, index| {
                line(app.look(dark), &of, (under, guests), &listed[index])
            }),
        );
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(titles)
        .child(el().h(1.0).fill(look.line))
        .child(
            col()
                // Each folder starts at its top.
                .key(format!("archive-list:{:?}:{}:{folder}", main.pane(), key.1))
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(lines),
        )
}

fn line(look: &Look, of: &Key, (under, guests): (usize, bool), entry: &Row) -> El {
    let full = entry.path.as_str();
    let name = full.get(under..).unwrap_or(full);
    let sign = if entry.directory {
        icon(&icons::FOLDER, 14.0).color(look.muted)
    } else {
        file_icons::of_path(name, look.kit.dark)
            .unwrap_or_else(|| icon(&icons::FILE, 14.0).color(look.muted))
    };
    let said = match &entry.link {
        Some(to) => format!("{name} → {to}"),
        None => name.to_owned(),
    };
    let said = drawn(&said, guests).into_owned();
    let words = text(said.clone())
        .key(format!("entry:{name}"))
        .font(SMALL)
        .color(look.text)
        .truncate()
        .min_w(0.0);
    // The name has the room that is left beside the sign, and is cut there.
    let words = row().grow(1.0).min_w(0.0).child(words);
    let date = entry.modified.map_or_else(
        || "-".to_owned(),
        |(year, month, day)| format!("{year}-{month:02}-{day:02}"),
    );
    let size = attached::bytes(entry.size);
    let shown = columns(look, [sign, words], size, date)
        .role("listitem")
        .focusable(true)
        .label(said)
        .hover_fill(look.hover);
    let (of, path, index) = (of.clone(), entry.path.clone(), entry.entry);
    shown.on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            match index {
                Some(index) => main.open_archive_member(&of, index, path.clone()),
                None => main.open_archive_folder(&of, format!("{path}/")),
            }
        }
    })
}

/// A text of the archive, a line a row.
fn texts(app: &App, name: &str, lines: Arc<[String]>, cut: bool, dark: bool) -> El {
    let look = app.look(dark);
    let longest = lines.iter().map(|line| line.chars().take(DRAWN).count());
    #[expect(clippy::cast_precision_loss, reason = "letters of a line")]
    let width = longest.max().unwrap_or(0) as f32 * LETTER + 24.0;
    let count = lines.len();
    let note = cut.then(|| {
        col().px(12.0).pb(4.0).child(
            text("Preview limited to the first 1 MB.")
                .font(TINY)
                .color(look.muted),
        )
    });
    let body = col()
        .key("archive-lines")
        .role("list")
        .label("Lines of the file")
        .w(width)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            LINE,
            |_: &App, index| index.to_string().into(),
            broadcast_view::rows(move |app: &App, index| {
                let words: String = lines[index].chars().take(DRAWN).collect();
                let drawn = text(words.clone())
                    .font(TINY.mono())
                    .color(app.look(dark).text);
                row()
                    .role("listitem")
                    .label(words)
                    .h(LINE)
                    .px(12.0)
                    .items_center()
                    .child(drawn)
            }),
        );
    col().grow(1.0).min_h(0.0).children(note).child(
        col()
            .key(format!("archive-text:{name}"))
            .grow(1.0)
            .min_h(0.0)
            .scroll_xy()
            .child(body),
    )
}

fn picture(look: &Look, name: &str, image: &rune::image::Image, natural: (u32, u32)) -> El {
    if !image.is_ready() {
        return said(look, "Loading...".to_owned());
    }
    if image.size().is_none() {
        return said(look, "This picture could not be shown.".to_owned());
    }
    #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
    let (width, height) = (natural.0.max(1) as f32, natural.1.max(1) as f32);
    let room = el()
        .role("img")
        .label(name)
        .size(width, height)
        .max_w_full()
        .pixels_fit(image.pixels(), SurfaceFit::Fit);
    col()
        .key(format!("archive-picture:{name}"))
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .px(16.0)
        .py(16.0)
        .child(room)
}
