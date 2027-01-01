//! The dialog that chooses a project's icon: the web app's `ProjectIconPickerDialog`.

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::TextInput;
use talia_native_client::project_setup::icon::{self as rules, Chosen};
use talia_native_client::project_setup::offered::{COLORS, EMOJI_CATEGORIES, ICON_CATEGORIES};
use talia_native_parts::button::Variant;
use talia_native_parts::values;

use super::icon::{chosen, drawing, names, shade};
use crate::app::project_setup::picker::{Picker, Tab};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::sign_in_view::{button, over_window};

/// As many as there are in a row where there is room.
const COLUMNS: usize = 8;
const CELL: f32 = 40.0;
const BETWEEN: f32 = 6.0;
const WIDTH: f32 = 420.0;
/// The dialog's room and its line, on both sides.
const INSIDE: f32 = 2.0 * (values::DIALOG_PAD + 1.0);

/// How many cells stand in a row of a window so wide.
fn columns(window: (f32, f32)) -> usize {
    let wide = WIDTH.min(window.0 - 2.0 * values::DIALOG_MARGIN) - INSIDE;
    let fits = |count: &usize| {
        let cells = (0..*count).map(|_| CELL + BETWEEN).sum::<f32>();
        cells - BETWEEN <= wide
    };
    (1..=COLUMNS).rev().find(fits).unwrap_or(1)
}

pub(crate) fn dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let picker = main.icon_picker()?;
    let project = main
        .view
        .shell
        .projects
        .iter()
        .find(|one| one.id == picker.project)?;
    let tabs = [
        (Tab::Icons, "icons", "Icons"),
        (Tab::Emoji, "emoji", "Emoji"),
        (Tab::Monogram, "monogram", "Monogram"),
    ];
    let tabs = tabs.map(|(tab, key, words)| segment(look, key, words, picker.tab == tab, tab));
    let pane = match picker.tab {
        Tab::Icons => icons_pane(look, picker, window),
        Tab::Emoji => emoji_pane(look, picker, window),
        Tab::Monogram => monogram_pane(look, picker),
    };
    let shown = picker.chosen().unwrap_or_else(|| Chosen::Monogram {
        text: rules::monogram(&project.title),
        color: picker.color.clone(),
    });
    let blocked = picker.chosen().is_none();
    let content = col()
        .gap(14.0)
        .child(text("Choose project icon").font(TITLE).color(look.text))
        .child(
            text("Choose an icon, emoji, or monogram.")
                .font(SMALL)
                .color(look.muted),
        )
        .child(
            row()
                .key("icon-tabs")
                .role("group")
                .label("Icon type")
                .padding(2.0)
                .gap(2.0)
                .radius(9.0)
                .fill(look.hover)
                .children(tabs),
        )
        // Each pane by its own key: the three are built differently.
        .child(
            col()
                .key(format!("icon-pane-{}", picker.tab as u8))
                .child(pane),
        )
        .children((picker.tab != Tab::Emoji).then(|| colors(look, picker)))
        .child(
            row()
                .key("icon-footer")
                .gap(8.0)
                .items_center()
                .child(chosen(look, &shown, 28.0))
                .child(
                    col().grow(1.0).min_w(0.0).child(
                        text(project.title.clone())
                            .font(SMALL)
                            .color(look.muted)
                            .truncate(),
                    ),
                )
                .child(button(
                    look,
                    "icon-cancel",
                    "Cancel",
                    Variant::Secondary,
                    false,
                    Main::close_icon_picker,
                ))
                .child(button(
                    look,
                    "icon-save",
                    "Save",
                    Variant::Default,
                    blocked,
                    Main::save_icon,
                )),
        );
    Some(over_window(
        look,
        "Choose project icon",
        WIDTH,
        Main::close_icon_picker,
        content,
    ))
}

fn segment(look: &Look, key: &str, words: &str, on: bool, tab: Tab) -> El {
    let one = col()
        .key(format!("icon-tab-{key}"))
        .role("button")
        .focusable(true)
        .label(words)
        .checked(on)
        .grow(1.0)
        .h(28.0)
        .center()
        .radius(7.0)
        .child(text(words.to_owned()).font(SMALL_MEDIUM).color(if on {
            look.text
        } else {
            look.muted
        }))
        .on_press(move |app: &mut App| {
            if let Some(picker) = app.main_mut().and_then(Main::icon_picker_mut) {
                picker.tab = tab;
            }
        });
    if on {
        one.fill(look.raised).box_shadow(look.raised_shadow)
    } else {
        one.hover_fill(look.hover)
    }
}

fn section(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(TINY).color(look.faint)
}

/// A column that scrolls, with the height the window leaves.
fn scrolled(key: &'static str, window: (f32, f32), rows: Vec<El>) -> El {
    let height = (window.1 - 360.0).clamp(160.0, 260.0);
    col()
        .key(key)
        .h(height)
        .gap(8.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
}

/// The icons of these names that there are, so many in a row.
fn grid(
    look: &Look,
    picker: &Picker,
    key: &str,
    names: &[&'static str],
    columns: usize,
) -> Vec<El> {
    names
        .chunks(columns)
        .enumerate()
        .map(|(index, chunk)| {
            let cells = chunk.iter().filter_map(|&name| {
                let drawn = drawing(name)?;
                let on = picker.name == name;
                let tint = if on {
                    shade(look, &picker.color)
                } else {
                    look.muted
                };
                let label = spoken(name);
                let cell = col()
                    .key(format!("icon-{name}"))
                    .role("button")
                    .focusable(true)
                    .label(label.clone())
                    .help(label)
                    .checked(on)
                    .w(CELL)
                    .h(CELL)
                    .center()
                    .radius(9.0)
                    .child(rune::icon(drawn, 18.0).color(tint))
                    .on_press(move |app: &mut App| {
                        if let Some(picker) = app.main_mut().and_then(Main::icon_picker_mut) {
                            name.clone_into(&mut picker.name);
                        }
                    });
                Some(if on {
                    cell.fill(look.hover)
                } else {
                    cell.hover_fill(look.hover)
                })
            });
            row()
                .key(format!("{key}-{index}"))
                .gap(BETWEEN)
                .children(cells)
        })
        .collect()
}

/// `folder-code` as `Folder Code`.
fn spoken(name: &str) -> String {
    let words = name.split('-').map(|part| {
        let mut letters = part.chars();
        let first = letters.next().map(|one| one.to_ascii_uppercase());
        first.into_iter().chain(letters).collect::<String>()
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The drawing's own name, which lives as long as the program.
fn known(name: &str) -> Option<&'static str> {
    names().find(|one| *one == name)
}

fn query_lens(app: &mut App) -> &mut rune::TextEdit {
    lens(app, |picker| &mut picker.query)
}

fn letters_lens(app: &mut App) -> &mut rune::TextEdit {
    lens(app, |picker| &mut picker.letters)
}

fn custom_lens(app: &mut App) -> &mut rune::TextEdit {
    lens(app, |picker| &mut picker.custom)
}

fn lens(app: &mut App, field: fn(&mut Picker) -> &mut rune::TextEdit) -> &mut rune::TextEdit {
    app.field(|main| main.icon_picker_mut().map(field))
}

fn input(
    look: &Look,
    edit: &rune::TextEdit,
    (key, label, hint): (&'static str, &'static str, &'static str),
    lens: fn(&mut App) -> &mut rune::TextEdit,
    typed: fn(&mut Picker),
) -> El {
    TextInput::new(edit)
        .label(label)
        .placeholder(hint)
        .width(None)
        .height(32.0)
        .text_style(SMALL)
        .on_edit(lens)
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(picker) = app.main_mut().and_then(Main::icon_picker_mut) {
                typed(picker);
            }
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_icon();
            }
        })
        .build(&look.kit)
        .key(key)
}

fn icons_pane(look: &Look, picker: &Picker, window: (f32, f32)) -> El {
    let search = input(
        look,
        &picker.query,
        (
            "icon-search",
            "Search Lucide icons",
            "Search all Lucide icons",
        ),
        query_lens,
        |_| {},
    );
    let columns = columns(window);
    let mut rows = Vec::new();
    match rules::search(names(), &picker.query.text) {
        Some(found) if found.is_empty() => {
            rows.push(text("No icons found.").font(SMALL).color(look.muted));
        }
        Some(found) => {
            let found: Vec<&'static str> = found.iter().filter_map(|name| known(name)).collect();
            rows.extend(grid(look, picker, "found", &found, columns));
        }
        None => {
            // A saved or picked icon outside the sections stays visible at the top.
            let listed: Vec<&str> = ICON_CATEGORIES
                .iter()
                .flat_map(|(_, names)| names.iter().copied())
                .collect();
            let mut current: Vec<&'static str> = Vec::new();
            for name in [Some(&picker.name), picker.saved.as_ref()]
                .into_iter()
                .flatten()
            {
                if let Some(name) = known(name)
                    && !listed.contains(&name)
                    && !current.contains(&name)
                {
                    current.push(name);
                }
            }
            if !current.is_empty() {
                rows.push(section(look, "Current"));
                rows.extend(grid(look, picker, "current", &current, columns));
            }
            for (words, names) in ICON_CATEGORIES {
                rows.push(section(look, words));
                rows.extend(grid(look, picker, words, names, columns));
            }
        }
    }
    col()
        .gap(10.0)
        .child(search)
        .child(scrolled("icon-grid", window, rows))
}

fn emoji_pane(look: &Look, picker: &Picker, window: (f32, f32)) -> El {
    let columns = columns(window);
    let mut rows = Vec::new();
    for (words, all) in EMOJI_CATEGORIES {
        rows.push(section(look, words));
        for (index, chunk) in all.chunks(columns).enumerate() {
            let cells = chunk.iter().map(|&(emoji, name)| {
                let on = picker.emoji == emoji;
                let cell = col()
                    .key(format!("emoji-{name}"))
                    .role("button")
                    .focusable(true)
                    .label(name)
                    .help(name)
                    .checked(on)
                    .w(CELL)
                    .h(CELL)
                    .center()
                    .radius(9.0)
                    .child(text(emoji).font(TITLE).color(look.text))
                    .on_press(move |app: &mut App| {
                        if let Some(picker) = app.main_mut().and_then(Main::icon_picker_mut) {
                            picker.pick_emoji(emoji);
                        }
                    });
                if on {
                    cell.fill(look.hover)
                } else {
                    cell.hover_fill(look.hover)
                }
            });
            rows.push(
                row()
                    .key(format!("{words}-{index}"))
                    .gap(BETWEEN)
                    .children(cells),
            );
        }
    }
    let written = picker.custom.text.trim();
    let wrong = !written.is_empty() && rules::first_emoji(written).is_none();
    let field = input(
        look,
        &picker.custom,
        ("icon-emoji", "Custom emoji", "Paste an emoji"),
        custom_lens,
        Picker::typed_emoji,
    );
    col()
        .gap(8.0)
        .child(scrolled("emoji-grid", window, rows))
        .child(section(look, "Or paste any emoji"))
        .child(field)
        .children(wrong.then(|| text("That is not an emoji.").font(TINY).color(look.failed)))
}

fn monogram_pane(look: &Look, picker: &Picker) -> El {
    let right = picker.chosen().is_some();
    let field = input(
        look,
        &picker.letters,
        ("icon-letters", "Letters", ""),
        letters_lens,
        |_| {},
    );
    col()
        .gap(6.0)
        .child(text("Letters").font(SMALL_MEDIUM).color(look.text))
        .child(el().w(112.0).child(field))
        .child(
            text("One or two letters or numbers.")
                .font(TINY)
                .color(if right { look.muted } else { look.failed }),
        )
}

fn colors(look: &Look, picker: &Picker) -> El {
    let dots = COLORS.iter().map(|&(value, words, _, swatch, _)| {
        let on = picker.color == value;
        let dot = col()
            .key(format!("color-{value}"))
            .role("button")
            .focusable(true)
            .label(words)
            .help(words)
            .checked(on)
            .size(20.0, 20.0)
            .radius(10.0)
            .center()
            .child(
                el().size(14.0, 14.0)
                    .radius(7.0)
                    .fill(rune::Color::srgb(swatch)),
            )
            .on_press(move |app: &mut App| {
                if let Some(picker) = app.main_mut().and_then(Main::icon_picker_mut) {
                    value.clone_into(&mut picker.color);
                }
            });
        if on {
            dot.border(1.5, look.text)
        } else {
            dot.hover_fill(look.hover)
        }
    });
    col()
        .key("icon-colors")
        .gap(6.0)
        .child(section(look, "Color"))
        .child(
            row()
                .role("group")
                .label("Icon color")
                .flex_wrap()
                .gap(2.0)
                .children(dots),
        )
}
