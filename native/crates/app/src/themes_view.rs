//! The themes of the page Appearance (`ThemeSettings.tsx`, `ThemeImportDialog.tsx`) and the theme
//! editor, which lies over the window so that what it changes is seen (`ThemeEditorPanel.tsx`).

use rune::{
    Color, El, FileDialogOptions, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, TextArea, TextInput};
use talia_native_client::theme_preview::Colors;
use talia_native_client::themes::{self, Mode, Theme};

use crate::app::appearance::{Answer, Bulk, Editor, GROUPS, SIMPLE, own_look};
use crate::app::theme_previews::CLASSIC;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE, painted};
use crate::settings_page::{CONTENT, card, heading, switch};
use crate::theme_inspect;
use crate::theme_previews::{self, Half};
use crate::theme_search_view;

/// Cards side by side.
const ACROSS: usize = 2;
const PANEL: f32 = 340.0;

fn button(words: &str, variant: ButtonVariant) -> Button {
    Button::new(words.to_owned())
        .variant(variant)
        .control_size(ControlSize::Small)
}

/// A button that does `act` to the app.
fn act(look: &Look, key: String, words: &str, act: impl Fn(&mut App) + Clone + 'static) -> El {
    button(words, ButtonVariant::Neutral)
        .on_press(act)
        .build(&look.kit)
        .key(key)
}

fn save_file(id: String) -> impl Fn(&mut App, &mut Tx) + Clone {
    move |_: &mut App, tx: &mut Tx| {
        let id = id.clone();
        let options = FileDialogOptions {
            title: "Export theme file".to_owned(),
            file_name: Some(format!("{id}.json")),
            ..FileDialogOptions::default()
        };
        tx.save_file(options, move |app: &mut App, chosen, _: &mut Tx| {
            if let Ok(Some(path)) = chosen {
                app.export_theme(&id, &path);
            }
        });
    }
}

/// The circles of a theme's appearances; each chooses the theme for its own.
fn halves(look: &Look, key: &str, id: &str, theme: &Theme, picked: [bool; 2]) -> El {
    let circles = Mode::BOTH
        .into_iter()
        .zip(picked)
        .filter_map(|(mode, picked)| {
            let colors = if id.is_empty() {
                Colors::standard(mode)
            } else {
                Colors::of(theme, mode)?
            };
            let one = Half {
                key,
                id,
                label: &theme.label,
                mode,
                picked,
                colors: &colors,
            };
            Some(theme_previews::half(look, &one))
        });
    row()
        .key("halves")
        .h(96.0)
        .gap(6.0)
        .items_center()
        .justify_center()
        .children(circles)
}

/// One theme: its colours, its name, and what can be done with it. `id` is "" for the app's own.
fn entry(look: &Look, main: &Main, id: &str, theme: &Theme, installed: bool, width: f32) -> El {
    let key = if id.is_empty() { "t3-code" } else { id }.to_owned();
    // The own look's card turns to the classic colours, and is then the classic theme's.
    let classic = id.is_empty() && main.classic_shown();
    let shown = classic
        .then(|| themes::find(main.device(), CLASSIC))
        .flatten();
    let own = id.is_empty();
    let (id, theme) = match &shown {
        Some(classic) => (CLASSIC, classic),
        None => (id, theme),
    };
    let label = if own {
        own_look().label
    } else {
        theme.label.clone()
    };
    let worn = Mode::BOTH.map(|mode| {
        let held = main.device().value(themes::half(mode));
        let held = held.as_str().unwrap_or_default();
        themes::chosen(main.device(), mode).map_or(id.is_empty(), |_| held == id)
    });
    let in_use = match worn {
        [true, true] => Some("In use"),
        [true, false] => Some("In use in light mode"),
        [false, true] => Some("In use in dark mode"),
        [false, false] => None,
    };
    let (only, help) = match (theme.colors(Mode::Light), theme.colors(Mode::Dark)) {
        (Some(_), None) => (Some("For light mode"), "Use for light mode only"),
        (None, Some(_)) => (Some("For dark mode"), "Use for dark mode only"),
        _ => (None, "Use for both light and dark"),
    };
    let chosen = id.to_owned();
    let mut name = row().key("name").gap(6.0).items_center().child(
        text(label.clone())
            .font(SMALL_MEDIUM)
            .color(look.text)
            .truncate(),
    );
    if classic {
        name = name.child(text("Classic").font(TINY).color(look.muted));
    }
    let mut shown_as = theme.clone();
    shown_as.label.clone_from(&label);
    let face = col()
        .key(format!("theme-card-{key}"))
        .role("button")
        .focusable(true)
        .label(label.clone())
        .help(help)
        .checked(in_use.is_some())
        .gap(6.0)
        .padding(10.0)
        .radius(8.0)
        .hover_fill(look.hover)
        .child(halves(look, &key, id, &shown_as, worn))
        .child(name)
        .child(
            text(in_use.or(only).unwrap_or(" ").to_owned())
                .font(TINY)
                .color(look.muted),
        )
        .on_press(move |app: &mut App| app.choose_theme(&chosen));
    let removing = main.theme_imports().removing.as_deref() == Some(id);
    // The question takes the button's place, and the button the question's: the keyboard goes
    // with them.
    let (ask, keep) = (
        format!("theme-remove-{key}"),
        format!("theme-remove-no-{key}"),
    );
    let actions = if removing {
        let gone = id.to_owned();
        vec![
            text("Remove?").font(TINY).color(look.text),
            button("Remove", ButtonVariant::Danger)
                .on_press(move |app: &mut App| app.remove_theme(&gone))
                .build(&look.kit)
                .key(format!("theme-remove-yes-{key}"))
                .label(format!("Remove {label}")),
            button("Keep", ButtonVariant::Neutral)
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.ask_to_remove_theme(None);
                        tx.focus_when_shown(ask.as_str(), false);
                    }
                })
                .build(&look.kit)
                .key(keep),
        ]
    } else {
        let mut actions = Vec::new();
        if installed {
            let edited = id.to_owned();
            actions.push(
                act(look, format!("theme-edit-{key}"), "Edit", move |app| {
                    app.edit_theme(Some(&edited));
                })
                .label(format!("Edit {}", theme.label)),
            );
        }
        let copied = id.to_owned();
        actions.push(
            act(look, format!("theme-duplicate-{key}"), "Copy", move |app| {
                app.duplicate_theme(&copied);
            })
            .label(format!("Duplicate {label}")),
        );
        if !id.is_empty() {
            let export = save_file(id.to_owned());
            actions.push(
                button("Export", ButtonVariant::Neutral)
                    .on_press(export)
                    .build(&look.kit)
                    .key(format!("theme-export-{key}"))
                    .label(format!("Export {label}")),
            );
        }
        if installed {
            let gone = id.to_owned();
            actions.push(
                button("Remove", ButtonVariant::Neutral)
                    .on_press(move |app: &mut App, tx: &mut Tx| {
                        if let Some(main) = app.main_mut() {
                            main.ask_to_remove_theme(Some(&gone));
                            if main.theme_imports().removing.is_some() {
                                tx.focus_when_shown(keep.as_str(), false);
                            }
                        }
                    })
                    .build(&look.kit)
                    .key(ask)
                    .label(format!("Remove {}", theme.label)),
            );
        }
        actions
    };
    col()
        .key(format!("theme-entry-{key}"))
        .w(width)
        .radius(10.0)
        .border(
            1.0,
            if in_use.is_some() {
                look.muted
            } else {
                look.line
            },
        )
        .child(face)
        .children(own.then(|| classic_button(look, classic)))
        .child(
            row()
                .key("actions")
                .px(8.0)
                .pb(8.0)
                .gap(4.0)
                .items_center()
                .children(actions),
        )
}

/// The history button of the own look's card.
fn classic_button(look: &Look, classic: bool) -> El {
    let words = if classic {
        "Use new colors"
    } else {
        "Use classic colors"
    };
    el().key("theme-classic")
        .absolute(8.0, 8.0)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .focusable(true)
        .label(words)
        .help(words)
        .checked(classic)
        .fill(if classic {
            look.hover
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(look.hover)
        .child(icon(&icons::HISTORY, 14.0).color(if classic { look.text } else { look.muted }))
        .on_press(App::toggle_classic_theme)
}

fn paste_field(app: &mut App) -> &mut TextEdit {
    app.theme_paste_field()
}

/// The ways to get a theme of one's own.
fn bring(look: &Look) -> El {
    let new = act(look, "theme-new".to_owned(), "Create theme", |app| {
        app.edit_theme(None);
    });
    let add = act(look, "theme-bring".to_owned(), "Add theme", App::add_theme);
    row()
        .key("theme-ways")
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .child(new)
        .child(add)
}

/// Where a theme's file is dropped, or chosen.
fn drop_box(look: &Look, file: Option<&str>) -> El {
    let choose = button("Choose files", ButtonVariant::Neutral)
        .on_press(|_: &mut App, tx: &mut Tx| {
            let options = FileDialogOptions {
                filters: vec![("Theme files".to_owned(), vec!["json".to_owned()])],
                ..FileDialogOptions::default()
            };
            tx.open_files(options, |app: &mut App, chosen, _: &mut Tx| {
                if let Ok(Some(paths)) = chosen {
                    app.import_theme_files(&paths);
                }
            });
        })
        .build(&look.kit)
        .key("theme-import");
    let words = file
        .unwrap_or("Drop talia or VS Code .json files")
        .to_owned();
    row()
        .key("theme-drop")
        .px(12.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .radius(12.0)
        .border(1.0, look.line)
        .on_drop_files(|app: &mut App, paths, _: &mut Tx| app.import_theme_files(paths))
        .child(
            col()
                .key("theme-drop-words")
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("Theme file").font(SMALL_MEDIUM).color(look.text))
                .child(text(words).font(TINY).color(look.muted).truncate()),
        )
        .child(choose)
        .child(act(
            look,
            "theme-search-open".to_owned(),
            "Search community themes",
            App::open_theme_search,
        ))
}

/// The theme of the dialog's field, as it will look (`StagedThemeRow`).
fn staged(look: &Look, main: &Main, theme: &Theme, file: Option<&str>) -> El {
    let installed = themes::installed(main.device())
        .iter()
        .any(|one| one.id == theme.id);
    let badge = if installed {
        "Already installed"
    } else {
        "Theme file"
    };
    let words = col()
        .key("theme-staged-words")
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(theme.label.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .children(file.map(|name| {
            text(name.to_owned())
                .font(TINY)
                .color(look.muted)
                .truncate()
        }));
    row()
        .key("theme-staged")
        .role("status")
        .label(format!("{}, {badge}", theme.label))
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .radius(12.0)
        .border(1.0, look.line)
        .child(theme_previews::swatch(look, theme))
        .child(words)
        .child(text(badge).font(TINY).color(look.muted))
}

/// The dialog "Add a theme".
pub(crate) fn adding(app: &App, main: &Main, dark: bool) -> Option<El> {
    if let Some(bulk) = &main.theme_imports().bulk {
        return Some(removal(app.look(dark), bulk));
    }
    let adding = main.theme_imports().adding.as_ref()?;
    let look = app.look(dark);
    let cancel = || {
        act(
            look,
            "theme-cancel".to_owned(),
            "Cancel",
            App::close_add_theme,
        )
    };
    let answer = |key: &str, words: &str, variant: ButtonVariant, answer: Answer| {
        button(words, variant)
            .on_press(move |app: &mut App| app.answer_import(answer))
            .build(&look.kit)
            .key(key.to_owned())
    };
    let mut body = Vec::new();
    if let Some(search) = &adding.search {
        body = theme_search_view::body(look, main, search);
    } else if adding.conflicts.is_empty() {
        let empty = adding.paste.text.trim().is_empty();
        let field = TextArea::new(&adding.paste)
            .label("Theme JSON")
            .placeholder(
                "{\n  \"version\": 1,\n  \"name\": \"Rosewood\",\n  \
                 \"appearance\": \"light\",\n  \"colors\": { ... }\n}",
            )
            .width(None)
            .rows(10)
            .on_edit(paste_field)
            .on_change(|app: &mut App, _: &mut Tx| app.theme_paste_typed())
            .build(&look.kit)
            .key("theme-pasted")
            .autofocus();
        body.push(drop_box(look, adding.file.as_deref()));
        let file = adding.file.as_deref();
        body.extend(
            adding
                .read
                .as_ref()
                .map(|theme| staged(look, main, theme, file)),
        );
        body.push(
            col()
                .key("theme-json")
                .gap(6.0)
                .child(text("Theme JSON").font(SMALL_MEDIUM).color(look.text))
                .child(field),
        );
        body.push(
            row()
                .key("theme-adding-buttons")
                .gap(8.0)
                .justify_end()
                .child(cancel())
                .child(
                    button("Add theme", ButtonVariant::Contrast)
                        .disabled(empty)
                        .on_press(App::import_pasted_theme)
                        .build(&look.kit)
                        .key("theme-add"),
                ),
        );
    } else {
        let labels: Vec<&str> = adding.conflicts.iter().map(|one| &*one.label).collect();
        let labels = labels.join(", ");
        body.push(
            col()
                .key("theme-taken")
                .role("alert")
                .label(format!("Already installed: {labels}"))
                .padding(12.0)
                .gap(4.0)
                .radius(12.0)
                .border(1.0, look.line)
                .child(
                    text("Already installed")
                        .font(SMALL_MEDIUM)
                        .color(look.text),
                )
                .child(text(labels).font(TINY).color(look.muted).wrap()),
        );
        let update = "theme-replace";
        body.push(
            row()
                .key("theme-taken-buttons")
                .gap(8.0)
                .flex_wrap()
                .child(answer(
                    update,
                    "Update existing",
                    ButtonVariant::Contrast,
                    Answer::Update,
                ))
                .child(answer(
                    "theme-keep-both",
                    "Keep both",
                    ButtonVariant::Neutral,
                    Answer::Keep,
                ))
                .child(act(
                    look,
                    "theme-back".to_owned(),
                    "Back",
                    App::back_from_theme_conflicts,
                ))
                .child(cancel()),
        );
    }
    if let Some(words) = &adding.error {
        body.push(
            row()
                .key("theme-refused")
                .role("alert")
                .label(words.clone())
                .child(
                    text(words.clone())
                        .font(SMALL)
                        .color(look.failed)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }
    let card = col()
        .key("add-theme")
        .role("dialog")
        .label("Add a theme")
        .w(640.0)
        .max_w_full()
        .max_h_full()
        .padding(20.0)
        .gap(14.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, App::close_add_theme)
        .child(text("Add a theme").font(TITLE).color(look.text))
        .child(
            text("talia or VS Code color themes.")
                .font(SMALL)
                .color(look.muted),
        )
        .child(
            col()
                .key("add-theme-body")
                .scroll(ScrollSpec::default())
                .min_h(0.0)
                .gap(14.0)
                .children(body),
        );
    Some(
        col()
            .key("add-theme-backdrop")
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

/// "Remove themes from …": which themes of a package go.
fn removal(look: &Look, bulk: &Bulk) -> El {
    let title = format!("Remove themes from “{}”?", bulk.package);
    let rows: Vec<El> = bulk
        .themes
        .iter()
        .map(|(id, label)| {
            let ticked = id.clone();
            let tick = Checkbox::new(bulk.ticked.contains(id))
                .label(label.as_str())
                .on_toggle(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.tick_theme_to_remove(&ticked);
                    }
                })
                .build(&look.kit)
                .key(format!("theme-tick-{id}"));
            row().key(id.as_str()).child(tick)
        })
        .collect();
    let count = bulk.ticked.len();
    let words = if count == 0 {
        "Remove selected".to_owned()
    } else {
        format!("Remove selected ({count})")
    };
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
        .modal(true, App::close_theme_removal)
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
                    "theme-remove-cancel".to_owned(),
                    "Cancel",
                    App::close_theme_removal,
                ))
                .child(
                    button(&words, ButtonVariant::Danger)
                        .disabled(count == 0)
                        .on_press(App::remove_ticked_themes)
                        .build(&look.kit)
                        .key("theme-remove-selected"),
                ),
        );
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
        .child(card)
}

/// The themes of the page Appearance.
pub(crate) fn section(look: &Look, main: &Main) -> El {
    let installed = themes::installed(main.device());
    let width = (CONTENT - 2.0 * 16.0 - 2.0 - (ACROSS - 1) as f32 * 8.0) / ACROSS as f32;
    let own = own_look();
    let mut cards = vec![entry(look, main, "", &own, false, width)];
    // The classic colours are not a card of their own: the own look's turns to them.
    let built = themes::built_in()
        .iter()
        .filter(|theme| theme.id != CLASSIC);
    cards.extend(built.map(|theme| entry(look, main, &theme.id, theme, false, width)));
    let published = themes::published(main.device());
    cards.extend((published.iter()).map(|theme| entry(look, main, &theme.id, theme, false, width)));
    cards.extend((installed.iter()).map(|theme| entry(look, main, &theme.id, theme, true, width)));
    let mut rows = Vec::new();
    let mut cards = cards.into_iter();
    loop {
        let line: Vec<El> = cards.by_ref().take(ACROSS).collect();
        if line.is_empty() {
            break;
        }
        let at = rows.len();
        rows.push(
            row()
                .key(format!("theme-row-{at}"))
                .gap(8.0)
                .items_stretch()
                .children(line),
        );
    }
    let grid = col().key("themes").padding(16.0).gap(8.0).children(rows);
    let mut held = vec![grid];
    held.push(bring(look));
    col()
        .key("appearance-themes")
        .gap(10.0)
        .child(heading(look, "Theme"))
        .child(card(look, held))
}

fn name_field(app: &mut App) -> &mut TextEdit {
    app.theme_name()
}

fn filter_field(app: &mut App) -> &mut TextEdit {
    app.theme_filter()
}

/// Escape empties a filter that has words, and only then closes the editor.
fn filter_key(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    let filter = app.theme_filter();
    if event.key != Key::Escape || filter.text.is_empty() {
        return false;
    }
    *filter = TextEdit::new("");
    true
}

fn color_field(mode: Mode, role: &'static str) -> impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit {
    move |app| app.theme_color(mode, role)
}

/// A colour's name, which outlines where the colour is used.
fn usage(look: &Look, editor: &Editor, mode: Mode, role: &'static str, name: &'static str) -> El {
    let on = editor.uses.as_ref().is_some_and(|uses| uses.role == role);
    let verb = if on { "Hide" } else { "Show" };
    row()
        .key(format!("theme-usage-{role}"))
        .role("button")
        .label(format!("{verb} {name} usage"))
        .checked(on)
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .radius(4.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            theme_inspect::toggle(app, tx, mode, role, name);
        })
        .child(
            text(name.to_owned())
                .font(if on { SMALL_MEDIUM } else { SMALL })
                .color(look.text)
                .truncate()
                .min_w(0.0),
        )
}

/// A colour: its name, what it looks like and its number.
fn color(
    look: &Look,
    editor: &Editor,
    mode: Mode,
    role: &'static str,
    name: &'static str,
) -> Option<El> {
    let edit = editor.field(mode, role)?;
    let colors = &editor.colors[usize::from(mode == Mode::Dark)];
    let field = TextInput::new(edit)
        .label(format!("{name} color"))
        .width(Some(112.0))
        .on_edit(color_field(mode, role))
        .on_change(move |app: &mut App, _: &mut Tx| app.theme_color_typed(mode, role))
        .build(&look.kit)
        .key(format!("theme-color-{}-{role}", mode.name()));
    Some(
        row()
            .key(role)
            .gap(8.0)
            .items_center()
            .child(
                el().size(20.0, 20.0)
                    .radius(6.0)
                    // The text's color at an eighth, so that a swatch near the panel's own color
                    // still shows its edge.
                    .border(1.0, look.text.alpha(0.12))
                    .fill(painted(colors, role)),
            )
            .child(usage(look, editor, mode, role, name))
            .child(field),
    )
}

fn minimize(look: &Look, minimized: bool) -> El {
    let (sign, words) = if minimized {
        (&icons::MAXIMIZE, "Expand the theme editor")
    } else {
        (&icons::MINIMIZE, "Minimize the theme editor")
    };
    row()
        .key("theme-editor-minimize")
        .role("button")
        .label(words)
        .focusable(true)
        .size(24.0, 24.0)
        .items_center()
        .justify_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| app.theme_editor_minimize())
        .child(icon(sign, 14.0).color(look.muted))
}

/// "{colour} · 3 uses" while they are outlined.
fn uses(look: &Look, editor: &Editor) -> Option<El> {
    let uses = editor.uses.as_ref()?;
    let count = uses.rects.len();
    let many = if count == 1 { "use" } else { "uses" };
    let words = format!("{} · {count} {many}", uses.name);
    Some(
        row()
            .key("theme-uses")
            .role("status")
            .label(words.clone())
            .px(14.0)
            .child(text(words).font(TINY).color(look.muted)),
    )
}

/// "Inspect app colors": the next press on the app names a colour.
fn inspect(look: &Look) -> El {
    act(look, "theme-inspect".to_owned(), "Pick from app", |app| {
        app.theme_editor_inspect()
    })
    .label("Inspect app colors")
}

/// The layer that takes the press while a colour is picked from the app.
fn picking(look: &Look, screen: Mode) -> El {
    let words = "Select an element · Esc to cancel";
    col()
        .key("theme-pick")
        .role("dialog")
        .label(words)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .items_center()
        .modal(false, |app: &mut App| app.theme_editor_inspect())
        .on_press(move |app: &mut App, tx: &mut Tx| theme_inspect::pick(app, tx, screen))
        .child(
            row()
                .key("theme-pick-words")
                .mt(12.0)
                .px(12.0)
                .py(6.0)
                .gap(12.0)
                .items_center()
                .radius(16.0)
                .border(1.0, look.line)
                .fill(look.raised)
                .box_shadow(look.raised_shadow)
                .child(text(words).font(SMALL).color(look.text))
                .child(act(look, "theme-pick-cancel".to_owned(), "Cancel", |app| {
                    app.theme_editor_inspect()
                })),
        )
}

/// The panel of the theme editor, over the window's right side.
pub(crate) fn editor(app: &App, dark: bool, height: f32) -> Option<El> {
    let editor = app.theme_editor.as_ref()?;
    app.main()?;
    let look = app.look(dark);
    let screen = if dark { Mode::Dark } else { Mode::Light };
    let mode = editor.mode(screen);
    if editor.picking {
        return Some(picking(look, screen));
    }
    let title = if editor.editing.is_some() {
        "Edit theme"
    } else {
        "New theme"
    };
    let name = TextInput::new(&editor.name)
        .label("Theme name")
        .placeholder(if editor.editing.is_some() {
            "Theme name"
        } else {
            "e.g. Rosewood"
        })
        .width(None)
        .autofocus()
        .on_edit(name_field)
        .on_change(|app: &mut App, _: &mut Tx| app.theme_name_typed())
        .on_submit(move |app: &mut App, _: &mut Tx| app.save_theme(mode))
        .build(&look.kit)
        .key("theme-name");
    let appearance = |one: Mode, words: &str| {
        let on = one == mode;
        let held = editor.has(one);
        button(
            words,
            if on {
                ButtonVariant::Contrast
            } else {
                ButtonVariant::Ghost
            },
        )
        .disabled(!held)
        .on_press(move |app: &mut App| app.theme_editor_mode(one))
        .build(&look.kit)
        .key(format!("theme-mode-{}", one.name()))
        .role("radio")
        .checked(on)
    };
    let advanced = editor.advanced;
    let locked = editor.locked().map(|words| {
        row()
            .key("theme-mode-why")
            .role("status")
            .label(words.clone())
            .child(text(words).font(TINY).color(look.muted).wrap())
    });
    let mut body = vec![
        name,
        row()
            .key("theme-modes")
            .role("radiogroup")
            .label("Appearance")
            .gap(6.0)
            .child(appearance(Mode::Light, "Light"))
            .child(appearance(Mode::Dark, "Dark")),
    ];
    body.extend(locked);
    body.push(
        row()
            .key("theme-advanced")
            .gap(8.0)
            .items_center()
            .child(
                text("Use advanced theme colors")
                    .font(SMALL)
                    .color(look.text)
                    .grow(1.0),
            )
            .child(
                switch(look, advanced)
                    .key("theme-advanced-switch")
                    .focusable(true)
                    .label("Use advanced theme colors")
                    .on_press(|app: &mut App| app.theme_editor_advanced()),
            ),
    );
    if advanced {
        let filter = TextInput::new(&editor.filter)
            .label("Filter colors")
            .placeholder("Filter colors")
            .width(None)
            .leading_icon(&icons::SEARCH)
            .leading_icon_size(14.0)
            .on_edit(filter_field)
            .build(&look.kit)
            .key("theme-filter")
            .on_key_preview(filter_key);
        body.push(filter);
        let query = editor.filter.text.trim().to_lowercase();
        let mut none = true;
        for (group, roles) in GROUPS {
            let mut rows = roles.iter();
            let rows: Vec<El> = rows
                .by_ref()
                .filter(|(_, name)| name.to_lowercase().contains(&query))
                .filter_map(|(role, name)| color(look, editor, mode, role, name))
                .collect();
            if rows.is_empty() {
                continue;
            }
            none = false;
            body.push(
                text(group)
                    .key(format!("group-{group}"))
                    .font(TINY)
                    .color(look.muted),
            );
            body.extend(rows);
        }
        if none {
            body.push(
                text("No matches.")
                    .key("theme-filter-none")
                    .font(TINY)
                    .color(look.muted),
            );
        }
    } else {
        body.push(
            text("Two colors, rest derived")
                .key("simple-note")
                .font(TINY)
                .color(look.muted),
        );
        let rows = SIMPLE.iter();
        body.extend(rows.filter_map(|(role, name)| color(look, editor, mode, role, name)));
    }
    let problem = editor.problem.as_ref().map(|words| {
        row()
            .key("theme-problem")
            .role("alert")
            .label(words.clone())
            .px(14.0)
            .child(text(words.clone()).font(SMALL).color(look.failed).wrap())
    });
    let head = row()
        .key("theme-editor-head")
        .px(14.0)
        .py(10.0)
        .items_center()
        .child(text(title).font(SMALL_MEDIUM).color(look.text).grow(1.0))
        .child(inspect(look))
        .child(minimize(look, editor.minimized))
        .child(act(
            look,
            "theme-editor-close".to_owned(),
            "Cancel",
            |app| {
                app.close_theme_editor();
            },
        ));
    let foot = row().key("theme-editor-foot").px(14.0).py(10.0).child(
        button(&app.theme_save_words(mode), ButtonVariant::Contrast)
            .on_press(move |app: &mut App| app.save_theme(mode))
            .build(&look.kit)
            .key("theme-save")
            .grow(1.0),
    );
    let top = 52.0;
    Some(
        col()
            .key("theme-editor")
            .role("dialog")
            .label(title)
            .pin(None, Some(top), Some(8.0), None)
            .w(PANEL)
            .max_h((height - top - 8.0).max(200.0))
            .radius(12.0)
            .border(1.0, look.line)
            .fill(look.raised)
            .box_shadow(look.raised_shadow)
            // The settings are a modal dialog: without being one over them, the editor's controls
            // could not be reached. A press beside it gives nothing up.
            .modal(false, |app: &mut App| app.close_theme_editor())
            .child(head)
            .children(uses(look, editor))
            .children((!editor.minimized).then(|| {
                col()
                    .key("theme-editor-body")
                    .scroll(ScrollSpec::default())
                    .min_h(0.0)
                    .px(14.0)
                    .py(4.0)
                    .gap(10.0)
                    .children(body)
            }))
            .children(problem.filter(|_| !editor.minimized))
            .children((!editor.minimized).then_some(foot)),
    )
}
