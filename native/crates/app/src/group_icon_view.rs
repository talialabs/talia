//! A group's icon as it is drawn, and the picker of "Edit group" (`ProjectIconPickerDialog.tsx`,
//! `ThreadGroupIconEditor.tsx`).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use rune::{Color, El, Icon, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use serde_json::Value;
use talia_native_client::group_icon::{self, Draft, Kind, picker};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::choices::{Choice, Segmented};

use crate::app::App;
use crate::app::group_icon::IconEdit;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};

const COLUMNS: usize = 8;

/// The drawing as an icon of the toolkit, which keeps it for as long as the app runs: one for
/// each name that was ever shown.
fn drawn(name: &str) -> Option<&'static Icon> {
    static DRAWN: LazyLock<Mutex<HashMap<&'static str, &'static Icon>>> =
        LazyLock::new(Mutex::default);
    let (name, body) = group_icon::drawing(name)?;
    let mut drawn = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
    Some(*drawn.entry(name).or_insert_with(|| {
        Box::leak(Box::new(Icon {
            name: Box::leak(format!("lucide-{name}").into_boxed_str()),
            view: 24.0,
            body,
        }))
    }))
}

/// The middle shade of a colour, as `#rrggbb`.
fn shade(color: &str) -> Color {
    let hex = picker().colors.get(group_icon::color_index(color));
    let hex = hex.and_then(|it| rune_kit::Hsv::from_hex(&it.2));
    hex.map_or(Color::TRANSPARENT, rune_kit::Hsv::to_color)
}

/// What lies behind a group and its threads, where its icon has a colour.
pub(crate) fn tint(look: &Look, value: &Value) -> Option<Color> {
    let color = group_icon::Icon::of(value)?.color()?;
    Some(if look.kit.dark {
        look.project(group_icon::color_index(color)).alpha(0.10)
    } else {
        shade(color).alpha(0.08)
    })
}

/// A group's icon, on a square of `size`.
pub(crate) fn glyph(look: &Look, value: &Value, size: f32) -> Option<El> {
    let color = |name: &str| look.project(group_icon::color_index(name));
    let square = el().size(size, size).center();
    Some(match group_icon::Icon::of(value)? {
        group_icon::Icon::Lucide { name, color: of } => {
            // The web app draws a folder for a name it does not know.
            let drawn = drawn(name).or_else(|| drawn("folder-code"))?;
            square.child(icon(drawn, size).color(color(of)))
        }
        group_icon::Icon::Emoji(emoji) => {
            square.child(text(emoji.to_owned()).font(SMALL).color(look.text))
        }
        group_icon::Icon::Monogram {
            text: letters,
            color: of,
        } => square
            .radius(4.0)
            .fill(color(of).alpha(0.14))
            .child(text(letters.to_owned()).font(TINY.mono()).color(color(of))),
    })
}

fn said(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(TINY).color(look.muted)
}

/// One press of a grid.
fn cell(look: &Look, key: String, label: &str, chosen: bool) -> El {
    let cell = el()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .h(44.0)
        .center()
        .radius(8.0)
        .role("button")
        .focusable(true)
        .label(label.to_owned())
        .checked(chosen)
        .hover_fill(look.hover);
    if chosen {
        cell.border(1.0, look.line).fill(look.hover)
    } else {
        cell
    }
}

/// Rows of eight, the last one filled up so that its cells are as wide as the others.
fn grid(key: String, cells: Vec<El>) -> El {
    let mut cells = cells.into_iter().peekable();
    let mut rows = Vec::new();
    while cells.peek().is_some() {
        let mut line: Vec<El> = cells.by_ref().take(COLUMNS).collect();
        line.resize_with(COLUMNS, || el().grow(1.0).min_w(0.0));
        rows.push(row().gap(6.0).children(line));
    }
    col().key(key).gap(6.0).children(rows)
}

fn icon_name(name: &str) -> String {
    let words = name.split('-').map(|part| {
        let mut letters = part.chars();
        let first = letters.next().map(|c| c.to_ascii_uppercase());
        first.into_iter().chain(letters).collect::<String>()
    });
    words.collect::<Vec<_>>().join(" ")
}

fn icon_grid(look: &Look, key: &str, names: &[&str], draft: &Draft) -> El {
    let cells = names.iter().filter_map(|&name| {
        let drawn = drawn(name)?;
        let chosen = draft.name == name;
        let color = if chosen {
            look.project(group_icon::color_index(&draft.color))
        } else {
            look.muted
        };
        let picked = name.to_owned();
        Some(
            cell(look, format!("{key}-{name}"), &icon_name(name), chosen)
                .child(icon(drawn, 18.0).color(color))
                .on_press(move |app: &mut App| {
                    app.pick_group_icon(|draft| draft.name.clone_from(&picked));
                }),
        )
    });
    grid(key.to_owned(), cells.collect())
}

/// What there is to pick, at most as high as `room`: the buttons under it are to stay in the window.
fn pane(key: &str, room: f32, children: Vec<El>) -> El {
    col()
        .key(key.to_owned())
        .h(room.clamp(96.0, 232.0))
        .gap(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(children)
}

fn lucide(look: &Look, edit: &IconEdit, draft: &Draft, room: f32) -> Vec<El> {
    let search = TextInput::new(&edit.search)
        .label("Search Lucide icons")
        .placeholder("Search all Lucide icons")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(App::group_icon_search)
        .build(&look.kit)
        .key("group-icon-search");
    let found = group_icon::search(&edit.search.text);
    let mut inside = Vec::new();
    match found {
        Some(found) if found.is_empty() => inside.push(said(look, "No icons found.")),
        Some(found) => inside.push(icon_grid(look, "group-found", &found, draft)),
        None => {
            let sections = &picker().sections;
            // A saved or picked icon that no section holds stays in sight at the top.
            let mut current: Vec<&str> = vec![&draft.name];
            current.extend(edit.saved.as_deref().filter(|&it| it != draft.name));
            current.retain(|name| {
                !(sections.iter()).any(|one| one.icons.iter().any(|icon| icon == name))
            });
            if !current.is_empty() {
                inside.push(said(look, "Current"));
                inside.push(icon_grid(look, "group-current", &current, draft));
            }
            for (at, section) in sections.iter().enumerate() {
                let names: Vec<&str> = section.icons.iter().map(String::as_str).collect();
                inside.push(said(look, &section.label));
                inside.push(icon_grid(look, &format!("group-glyph{at}"), &names, draft));
            }
        }
    }
    vec![search, pane("group-icon-pane", room, inside)]
}

fn emoji(look: &Look, edit: &IconEdit, draft: &Draft, room: f32) -> Vec<El> {
    let mut inside = Vec::new();
    for (at, section) in picker().emojis.iter().enumerate() {
        inside.push(said(look, &section.label));
        let cells = section.emojis.iter().map(|one| {
            let picked = one.emoji.clone();
            let chosen = draft.emoji == one.emoji;
            cell(
                look,
                format!("group-emoji{at}-{}", one.label),
                &one.label,
                chosen,
            )
            .child(text(one.emoji.clone()).font(TITLE).color(look.text))
            .on_press(move |app: &mut App| app.pick_group_emoji(&picked))
        });
        inside.push(grid(format!("group-emojis{at}"), cells.collect()));
    }
    let custom = TextInput::new(&edit.custom)
        .label("Custom emoji")
        .placeholder("Paste an emoji")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(App::group_icon_custom)
        .on_submit(|app: &mut App, _: &mut Tx| app.submit_group())
        .build(&look.kit)
        .key("group-icon-custom");
    vec![
        pane("group-emoji-pane", room, inside),
        said(look, "Or paste any emoji"),
        custom,
    ]
}

fn monogram(look: &Look, edit: &IconEdit) -> Vec<El> {
    let field = TextInput::new(&edit.letters)
        .label("Letters")
        .width(Some(112.0))
        .height(30.0)
        .text_style(SMALL)
        .on_edit(App::group_icon_letters)
        .on_submit(|app: &mut App, _: &mut Tx| app.submit_group())
        .build(&look.kit)
        .key("group-icon-letters");
    let right = group_icon::letters(&edit.letters.text).is_some();
    let hint = text("One or two letters or numbers.")
        .font(TINY)
        .color(if right { look.muted } else { look.failed });
    vec![said(look, "Letters"), row().child(field), hint]
}

/// The dots of the colors, each so wide and so far from the next, in as few lines as have room in
/// `wide`, and as many in each: none is left alone on the last.
pub(crate) fn in_lines(dots: Vec<El>, (cell, gap): (f32, f32), wide: f32) -> El {
    let in_one = |lines: usize| dots.len().div_ceil(lines);
    let fits = |lines: &usize| {
        let across: f32 = (0..in_one(*lines)).map(|_| cell + gap).sum();
        across - gap <= wide
    };
    let lines = (1..=dots.len()).find(fits).unwrap_or(1);
    let each = in_one(lines);
    let mut dots = dots.into_iter();
    let lines: Vec<El> = (0..lines)
        .map(|_| row().gap(gap).children(dots.by_ref().take(each)))
        .collect();
    col()
        .role("group")
        .label("Icon color")
        .gap(gap)
        .children(lines)
}

fn colors(look: &Look, draft: &Draft, wide: f32) -> El {
    let dots = picker().colors.iter().map(|(value, label, _)| {
        let chosen = draft.color == *value;
        let picked = value.clone();
        let dot = el().size(16.0, 16.0).radius(8.0).fill(shade(value));
        let around = el()
            .key(format!("group-color-{value}"))
            .size(22.0, 22.0)
            .radius(11.0)
            .center()
            .role("button")
            .focusable(true)
            .label(label.clone())
            .help(label.clone())
            .checked(chosen)
            .hover_fill(look.hover)
            .child(dot)
            .on_press(move |app: &mut App| {
                app.pick_group_icon(|draft| draft.color.clone_from(&picked));
            });
        if chosen {
            around.border(1.5, look.text)
        } else {
            around
        }
    });
    col()
        .key("group-icon-colors")
        .gap(6.0)
        .child(said(look, "Color"))
        .child(in_lines(dots.collect(), (22.0, 4.0), wide))
}

/// How the heading will look, and the picker. `wide` is the room across, `room` that for the icons
/// from top to bottom.
pub(crate) fn editor(
    look: &Look,
    edit: &IconEdit,
    name: &str,
    count: usize,
    (wide, room): (f32, f32),
) -> El {
    let draft = edit.draft();
    // What would be saved; while that is not right yet, no icon.
    let chosen = edit.chosen().flatten();
    let remove = chosen.is_some().then(|| {
        Button::new("Remove icon")
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(App::remove_group_icon)
            .key("group-icon-remove")
            .press_on_return()
    });
    let preview = row()
        .key("group-icon-preview")
        .h(36.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(look.hover)
        .children(chosen.as_ref().and_then(|value| glyph(look, value, 16.0)))
        .child(
            text(name.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(said(look, &count.to_string()));
    let kinds = [
        (Kind::Lucide, "group-icon-kind-icons", "Icons"),
        (Kind::Emoji, "group-icon-kind-emoji", "Emoji"),
        (Kind::Monogram, "group-icon-kind-monogram", "Monogram"),
    ];
    let kinds = Segmented::new("group-icon-kind", "Icon type")
        .fill()
        .choices(kinds.map(|(kind, key, words)| {
            Choice::new(key, words, draft.kind == kind)
                .on_press(move |app: &mut App| app.group_icon_kind(kind))
        }))
        .build(look.paint());
    let inside = match draft.kind {
        Kind::Lucide => lucide(look, edit, &draft, room),
        Kind::Emoji => emoji(look, edit, &draft, room),
        Kind::Monogram => monogram(look, edit),
    };
    col()
        .key("group-icon-editor")
        .gap(10.0)
        .child(
            row()
                .items_center()
                .child(said(look, "Preview").grow(1.0))
                .children(remove),
        )
        .child(preview)
        .child(kinds)
        .child(col().key("group-icon-kind-pane").gap(8.0).children(inside))
        .children((draft.kind != Kind::Emoji).then(|| colors(look, &draft, wide)))
}

/// The icon that stands for a group where one is offered.
pub(crate) fn offered(look: &Look, value: Option<&Value>) -> El {
    let own = value.and_then(|value| glyph(look, value, 16.0));
    own.unwrap_or_else(|| {
        el().size(16.0, 16.0)
            .center()
            .child(icon(&icons::LIST_TREE, 16.0).color(look.muted))
    })
}
