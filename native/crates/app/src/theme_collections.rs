//! The themes of one package (`CustomThemeCollectionCard`): one card, whose circle of an appearance
//! opens a fan of the package's variants, and whose "Remove" asks which of them go.

use rune::{Color, El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::theme_preview::{Colors, variant_labels};
use talia_native_client::themes::{self, Mode, Theme};

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::theme_previews::{self, CIRCLE};
use crate::themes_view::{act, save_file};

/// The installed themes by their package, in the order the packages first appear. A theme of no
/// package is alone.
pub(crate) fn groups(installed: &[Theme]) -> Vec<Vec<&Theme>> {
    let mut groups: Vec<Vec<&Theme>> = Vec::new();
    for theme in installed {
        let of = theme.collection.as_ref().map(|one| &one.0);
        let held = groups
            .iter_mut()
            .find(|group| of.is_some() && group[0].collection.as_ref().map(|one| &one.0) == of);
        match held {
            Some(group) => group.push(theme),
            None => groups.push(vec![theme]),
        }
    }
    groups
}

/// Whether a theme is the one an appearance wears.
fn worn(main: &Main, theme: &Theme, mode: Mode) -> bool {
    themes::chosen(main.device(), mode).is_some_and(|one| one.id == theme.id)
}

/// The theme of the package that the card stands for: the one picked last, or one that is worn.
fn shown<'a>(main: &Main, id: &str, group: &[&'a Theme]) -> &'a Theme {
    let picked = main.shown_variant(id);
    let at = group.iter().position(|one| Some(one.id.as_str()) == picked);
    let used = || {
        group
            .iter()
            .position(|one| Mode::BOTH.iter().any(|mode| worn(main, one, *mode)))
    };
    group[at.or_else(used).unwrap_or(0)]
}

/// One variant of a package in one appearance.
struct Variant<'a> {
    theme: &'a Theme,
    name: &'a str,
    colors: Colors,
}

fn root(look: &Look, main: &Main, id: &str, mode: Mode, all: &[Variant<'_>], x: f32) -> Vec<El> {
    let picked = all.iter().find(|one| worn(main, one.theme, mode));
    let Some(selected) = picked.or_else(|| all.first()) else {
        return Vec::new();
    };
    let name = mode.name();
    let words = if all.len() > 1 {
        format!(
            "Choose {name} variant, {} options, currently {}",
            all.len(),
            selected.name
        )
    } else {
        format!("Use {name} variant, currently {}", selected.name)
    };
    let collection = id.to_owned();
    let chosen = selected.theme.id.clone();
    let shown_on_hover = id.to_owned();
    let shown_on_focus = id.to_owned();
    let mut circle = el()
        .key(format!("theme-fan-root-{id}-{name}"))
        .absolute(x - CIRCLE / 2.0, 8.0)
        .size(CIRCLE, CIRCLE)
        .radius(CIRCLE / 2.0)
        .role("button")
        .focusable(true)
        .label(words)
        .help(format!("{}: {}", titled(mode), selected.name))
        .checked(picked.is_some())
        .child(theme_previews::circle(look, &selected.colors, mode))
        .on_hover_change(move |app: &mut App, inside, _: &mut Tx| {
            if inside && let Some(main) = app.main_mut() {
                main.open_fan(&shown_on_hover, mode);
            }
        })
        .on_focus_change(move |app: &mut App, focused, _: &mut Tx| {
            if focused && let Some(main) = app.main_mut() {
                main.open_fan_of_focus(&shown_on_focus, mode);
            }
        })
        .on_press(move |app: &mut App| app.choose_variant(&collection, &chosen, mode));
    if picked.is_some() {
        let sign = if mode == Mode::Light {
            &icons::SUN
        } else {
            &icons::MOON
        };
        circle = circle
            .child(
                el().size(CIRCLE, CIRCLE)
                    .absolute(0.0, 0.0)
                    .radius(CIRCLE / 2.0)
                    .border(2.0, look.muted),
            )
            .child(
                el().size(16.0, 16.0)
                    .absolute(CIRCLE - 14.0, CIRCLE - 14.0)
                    .radius(8.0)
                    .center()
                    .fill(look.raised)
                    .border(1.0, look.line)
                    .child(icon(sign, 10.0).color(look.text)),
            );
    }
    let mut under = row()
        .key(format!("theme-fan-name-{id}-{name}"))
        .absolute(x - 48.0, 76.0)
        .w(96.0)
        .gap(4.0)
        .items_center()
        .justify_center()
        .child(
            text(selected.name.to_owned())
                .font(TINY)
                .color(look.text)
                .truncate()
                .min_w(0.0),
        );
    if all.len() > 1 {
        under = under.child(
            el().px(4.0).radius(7.0).fill(look.hover).child(
                text(format!("+{}", all.len() - 1))
                    .font(TINY)
                    .color(look.muted),
            ),
        );
    }
    vec![circle, under]
}

/// The small circles of the fan, over the appearance's own.
fn fan(look: &Look, main: &Main, id: &str, mode: Mode, all: &[Variant<'_>], x: f32) -> Vec<El> {
    if main.fan() != Some((id, mode)) || all.len() < 2 {
        return Vec::new();
    }
    let name = mode.name();
    let options = all.iter().enumerate().map(|(at, one)| {
        let progress = at as f32 / (all.len() - 1) as f32 - 0.5;
        let held = worn(main, one.theme, mode);
        let words = format!("Use {} for {name} mode", one.name);
        let collection = id.to_owned();
        let chosen = one.theme.id.clone();
        el().key(format!("theme-fan-{}-{name}", one.theme.id))
            .absolute(x + progress * 68.0 - 14.0, 4.0 + progress.abs() * 10.0)
            .size(28.0, 28.0)
            .radius(14.0)
            .center()
            .role("button")
            .focusable(true)
            .label(if held {
                format!("{words}, currently active")
            } else {
                words.clone()
            })
            .help(words)
            .checked(held)
            .fill(look.raised)
            .border(
                if held { 2.0 } else { 1.0 },
                if held { look.muted } else { look.line },
            )
            .hover_scale(1.1)
            .child(theme_previews::spots(&one.colors, mode, 22.0))
            .on_press(move |app: &mut App| app.choose_variant(&collection, &chosen, mode))
    });
    options.collect()
}

fn titled(mode: Mode) -> &'static str {
    match mode {
        Mode::Light => "Light",
        Mode::Dark => "Dark",
    }
}

/// The card of a package with several themes.
pub(crate) fn card(look: &Look, main: &Main, group: &[&Theme], width: f32) -> El {
    let (id, label) = group[0].collection.clone().unwrap_or_default();
    let labels: Vec<&str> = group.iter().map(|one| one.label.as_str()).collect();
    let names = variant_labels(&labels);
    let inner = width - 22.0;
    let shown = shown(main, &id, group);
    // Each appearance's fan follows its circle, so that the keyboard goes into it from there.
    let mut circles = Vec::new();
    for (mode, offset) in [(Mode::Light, -52.0), (Mode::Dark, 52.0)] {
        let all: Vec<Variant<'_>> = group
            .iter()
            .zip(&names)
            .filter_map(|(theme, name)| {
                let colors = Colors::of(theme, mode)?;
                Some(Variant {
                    theme,
                    name,
                    colors,
                })
            })
            .collect();
        let x = inner / 2.0 + offset;
        circles.extend(root(look, main, &id, mode, &all, x));
        circles.extend(fan(look, main, &id, mode, &all, x));
    }
    let area = el()
        .key("fan")
        .w(inner)
        .h(96.0)
        .role("group")
        .label("Light and dark theme variants")
        .on_hover_change(|app: &mut App, inside, _: &mut Tx| {
            if !inside && let Some(main) = app.main_mut() {
                main.close_fan();
            }
        })
        // The keyboard has left both circles and their fans.
        .on_focus_within_change(|app: &mut App, within, _: &mut Tx| {
            if !within && let Some(main) = app.main_mut() {
                main.close_fan();
            }
        })
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            if event.key != Key::Escape {
                return false;
            }
            let Some(main) = app.main_mut() else {
                return false;
            };
            let Some((id, mode)) = main.fan() else {
                return false;
            };
            let circle = format!("theme-fan-root-{id}-{}", mode.name());
            // From one of the fan's own circles the keyboard goes back to the appearance's.
            if tx.focused().is_some_and(|key| key != circle) {
                main.return_to_circle();
                tx.focus(circle, false);
            }
            main.close_fan();
            true
        })
        .children(circles);
    let whole = id.clone();
    let face = col()
        .key(format!("theme-card-collection-{id}"))
        .role("button")
        .focusable(true)
        .label(label.clone())
        .help("Use the first variants for light and dark")
        .gap(6.0)
        .padding(10.0)
        .radius(8.0)
        .hover_fill(look.hover)
        .child(area)
        .child(
            text(label.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .child(text(" ").font(TINY))
        .on_press(move |app: &mut App| app.use_theme_collection(&whole));
    let key = format!("collection-{id}");
    let edited = shown.id.clone();
    let copied = shown.id.clone();
    let gone = id.clone();
    let export = save_file(shown.id.clone());
    let actions = row()
        .key("actions")
        .px(8.0)
        .pb(8.0)
        .gap(4.0)
        .items_center()
        .child(
            act(look, format!("theme-edit-{key}"), "Edit", move |app| {
                app.edit_theme(Some(&edited));
            })
            .label(format!("Edit {}", shown.label)),
        )
        .child(
            act(look, format!("theme-duplicate-{key}"), "Copy", move |app| {
                app.duplicate_theme(&copied);
            })
            .label(format!("Duplicate {}", shown.label)),
        )
        .child(
            Button::new("Export")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(export)
                .build(&look.kit)
                .key(format!("theme-export-{key}"))
                .label(format!("Export {}", shown.label)),
        )
        .child(
            act(look, format!("theme-remove-{key}"), "Remove", move |app| {
                app.ask_to_remove_collection(&gone);
            })
            .label(format!("Remove themes from {label}")),
        );
    col()
        .key(format!("theme-entry-{key}"))
        .w(width)
        .radius(10.0)
        .border(1.0, look.line)
        .child(face)
        .child(actions)
}

/// "Remove themes from “…”?": which of a package's themes go.
pub(crate) fn removing(app: &App, main: &Main, dark: bool) -> Option<El> {
    let (id, checked) = main.leaving_collection()?;
    let installed = themes::installed(main.device());
    let group: Vec<&Theme> = installed
        .iter()
        .filter(|one| one.collection.as_ref().is_some_and(|held| held.0 == id))
        .collect();
    let label = group.first()?.collection.clone()?.1;
    let look = app.look(dark);
    let rows = group.iter().map(|theme| {
        let on = checked.contains(&theme.id);
        let chosen = theme.id.clone();
        let spots = Mode::BOTH.into_iter().filter_map(|mode| {
            let colors = Colors::of(theme, mode)?;
            Some(theme_previews::spots(&colors, mode, 28.0))
        });
        row()
            .key(format!("theme-leaving-{}", theme.id))
            .role("checkbox")
            .focusable(true)
            .label(theme.label.clone())
            .checked(on)
            .px(12.0)
            .py(8.0)
            .gap(10.0)
            .items_center()
            .radius(10.0)
            .border(1.0, if on { look.muted } else { look.line })
            .hover_fill(look.hover)
            .child(
                el().size(16.0, 16.0)
                    .radius(4.0)
                    .center()
                    .border(1.0, look.muted)
                    .children(on.then(|| icon(&icons::CHECK, 12.0).color(look.text))),
            )
            .child(row().gap(4.0).children(spots))
            .child(
                text(theme.label.clone())
                    .font(SMALL)
                    .color(look.text)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .on_press(move |app: &mut App| app.check_leaving_theme(&chosen))
    });
    let count = checked.len();
    let words = if count == 0 {
        "Remove selected".to_owned()
    } else {
        format!("Remove selected ({count})")
    };
    let title = format!("Remove themes from “{label}”?");
    let card = col()
        .key("remove-themes")
        .role("dialog")
        .label(title.clone())
        .w(480.0)
        .max_w_full()
        .max_h_full()
        .padding(20.0)
        .gap(14.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, App::keep_the_collection)
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(
            text(
                "Select the variants you want to remove. You can restore them by importing the \
                 extension again.",
            )
            .font(SMALL)
            .color(look.muted)
            .wrap(),
        )
        .child(
            col()
                .key("remove-themes-list")
                .scroll(ScrollSpec::default())
                .min_h(0.0)
                .gap(8.0)
                .children(rows),
        )
        .child(
            row()
                .key("remove-themes-buttons")
                .gap(8.0)
                .justify_end()
                .child(act(
                    look,
                    "theme-leaving-cancel".to_owned(),
                    "Cancel",
                    |app| {
                        app.keep_the_collection();
                    },
                ))
                .child(
                    Button::new(words)
                        .variant(ButtonVariant::Danger)
                        .control_size(ControlSize::Small)
                        .disabled(count == 0)
                        .on_press(App::remove_checked_themes)
                        .build(&look.kit)
                        .key("theme-leaving-remove"),
                ),
        );
    Some(
        col()
            .key("remove-themes-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(24.0)
            .py(48.0)
            .fill(Color::BLACK.alpha(0.2))
            .hit()
            .child(card),
    )
}
