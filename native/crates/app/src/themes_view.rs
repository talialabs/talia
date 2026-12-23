//! The themes of the page Appearance (`ThemeSettings.tsx`, `ThemeImportDialog.tsx`) and the theme
//! editor, which lies over the window so that what it changes is seen (`ThemeEditorPanel.tsx`).

use rune::{El, FileDialogOptions, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, TextArea, TextInput};
use talia_native_client::themes::{self, Mode, Theme};

use crate::app::appearance::{Answer, Editor, GROUPS, SIMPLE, own_look};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, painted};
use crate::settings_page::{CONTENT, card, heading, switch};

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

/// The two colours a theme shows itself by: its ground with its accent on it.
fn circle(theme: &Theme, mode: Mode) -> Option<El> {
    let colors = theme.colors(mode)?;
    Some(
        el().size(22.0, 22.0)
            .radius(11.0)
            .border(1.0, painted(colors, "border"))
            .fill(painted(colors, "canvas"))
            .center()
            .child(
                el().size(10.0, 10.0)
                    .radius(5.0)
                    .fill(painted(colors, "accent")),
            ),
    )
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

/// One theme: its colours, its name, and what can be done with it. `id` is "" for the app's own.
fn entry(look: &Look, main: &Main, id: &str, theme: &Theme, installed: bool, width: f32) -> El {
    let key = if id.is_empty() { "t3-code" } else { id }.to_owned();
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
    let only = match (theme.colors(Mode::Light), theme.colors(Mode::Dark)) {
        (Some(_), None) => Some("For light mode"),
        (None, Some(_)) => Some("For dark mode"),
        _ => None,
    };
    let chosen = id.to_owned();
    let face = col()
        .key(format!("theme-card-{key}"))
        .role("button")
        .focusable(true)
        .label(theme.label.clone())
        .checked(in_use.is_some())
        .gap(6.0)
        .padding(10.0)
        .radius(8.0)
        .hover_fill(look.hover)
        .child(
            row().gap(6.0).children(
                Mode::BOTH
                    .into_iter()
                    .filter_map(|mode| circle(theme, mode)),
            ),
        )
        .child(
            text(theme.label.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .child(
            text(in_use.or(only).unwrap_or(" ").to_owned())
                .font(TINY)
                .color(look.muted),
        )
        .on_press(move |app: &mut App| app.choose_theme(&chosen));
    let removing = main.theme_imports().removing.as_deref() == Some(id);
    let actions = if removing {
        let gone = id.to_owned();
        vec![
            text("Remove?").font(TINY).color(look.text),
            button("Remove", ButtonVariant::Danger)
                .on_press(move |app: &mut App| app.remove_theme(&gone))
                .build(&look.kit)
                .key(format!("theme-remove-yes-{key}"))
                .label(format!("Remove {}", theme.label)),
            act(look, format!("theme-remove-no-{key}"), "Keep", |app| {
                if let Some(main) = app.main_mut() {
                    main.ask_to_remove_theme(None);
                }
            }),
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
            .label(format!("Duplicate {}", theme.label)),
        );
        if !id.is_empty() {
            let export = save_file(id.to_owned());
            actions.push(
                button("Export", ButtonVariant::Neutral)
                    .on_press(export)
                    .build(&look.kit)
                    .key(format!("theme-export-{key}"))
                    .label(format!("Export {}", theme.label)),
            );
        }
        if installed {
            let gone = id.to_owned();
            actions.push(
                act(look, format!("theme-remove-{key}"), "Remove", move |app| {
                    if let Some(main) = app.main_mut() {
                        main.ask_to_remove_theme(Some(&gone));
                    }
                })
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

/// What an import said, and what it asks.
fn answers(look: &Look, main: &Main) -> Vec<El> {
    let imports = main.theme_imports();
    let mut rows: Vec<El> = (imports.said.iter().enumerate())
        .map(|(at, (words, failed))| {
            row()
                .key(format!("theme-said-{at}"))
                .role(if *failed { "alert" } else { "status" })
                .label(words.clone())
                .px(16.0)
                .py(8.0)
                .child(
                    text(words.clone())
                        .font(SMALL)
                        .color(if *failed { look.failed } else { look.muted })
                        .wrap(),
                )
        })
        .collect();
    if let Some(theme) = imports.waiting.first() {
        let words = format!("A theme named \"{}\" is already installed.", theme.label);
        let answer = |key: &str, words: &str, answer: Answer| {
            act(look, key.to_owned(), words, move |app| {
                app.answer_import(answer);
            })
        };
        rows.push(
            row()
                .key("theme-taken")
                .role("alert")
                .label(words.clone())
                .px(16.0)
                .py(8.0)
                .gap(8.0)
                .items_center()
                .child(
                    text(words)
                        .font(SMALL)
                        .color(look.text)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(answer("theme-replace", "Replace it", Answer::Replace))
                .child(answer("theme-keep-both", "Keep both", Answer::Keep))
                .child(answer("theme-skip", "Skip", Answer::Skip)),
        );
    }
    rows
}

fn paste_field(app: &mut App) -> &mut TextEdit {
    app.theme_paste_field()
}

/// The ways to get a theme of one's own.
fn bring(look: &Look, main: &Main) -> Vec<El> {
    let choose = button("Import theme file", ButtonVariant::Neutral)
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
    let pasting = main.theme_imports().pasting;
    let paste = act(look, "theme-paste".to_owned(), "Paste a theme", |app| {
        if let Some(main) = app.main_mut() {
            main.toggle_theme_paste();
        }
    });
    let new = act(look, "theme-new".to_owned(), "New theme", |app| {
        app.edit_theme(None);
    });
    let mut rows = vec![
        row()
            .key("theme-bring")
            .px(16.0)
            .py(12.0)
            .gap(8.0)
            .child(choose)
            .child(paste.expanded(pasting))
            .child(new),
    ];
    if pasting {
        let empty = main.theme_imports().paste.text.trim().is_empty();
        let field = TextArea::new(&main.theme_imports().paste)
            .label("Theme JSON")
            .placeholder(
                "{ \"version\": 1, \"name\": \"…\", \"appearance\": \"dark\", \"colors\": {} }",
            )
            .width(None)
            .rows(6)
            .on_edit(paste_field)
            .build(&look.kit)
            .key("theme-pasted");
        rows.push(
            col()
                .key("theme-pasting")
                .px(16.0)
                .py(12.0)
                .gap(8.0)
                .child(field)
                .child(
                    row().child(
                        button("Add theme", ButtonVariant::Contrast)
                            .disabled(empty)
                            .on_press(|app: &mut App| app.import_pasted_theme())
                            .build(&look.kit)
                            .key("theme-add"),
                    ),
                ),
        );
    }
    rows
}

/// The themes of the page Appearance.
pub(crate) fn section(look: &Look, main: &Main) -> El {
    let installed = themes::installed(main.device());
    let width = (CONTENT - 2.0 * 16.0 - 2.0 - (ACROSS - 1) as f32 * 8.0) / ACROSS as f32;
    let own = own_look();
    let mut cards = vec![entry(look, main, "", &own, false, width)];
    let built = themes::built_in().iter();
    cards.extend(built.map(|theme| entry(look, main, &theme.id, theme, false, width)));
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
    held.extend(answers(look, main));
    held.extend(bring(look, main));
    col()
        .key("appearance-themes")
        .gap(10.0)
        .child(heading(look, "Theme"))
        .child(card(look, held))
}

fn name_field(app: &mut App) -> &mut TextEdit {
    app.theme_name()
}

fn color_field(mode: Mode, role: &'static str) -> impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit {
    move |app| app.theme_color(mode, role)
}

/// A colour: its name, what it looks like and its number.
fn color(look: &Look, editor: &Editor, mode: Mode, role: &'static str, name: &str) -> Option<El> {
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
                    .border(1.0, look.line)
                    .fill(painted(colors, role)),
            )
            .child(
                text(name.to_owned())
                    .font(SMALL)
                    .color(look.text)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(field),
    )
}

/// The panel of the theme editor, over the window's right side.
pub(crate) fn editor(app: &App, dark: bool, height: f32) -> Option<El> {
    let editor = app.theme_editor.as_ref()?;
    app.main()?;
    let look = app.look(dark);
    let screen = if dark { Mode::Dark } else { Mode::Light };
    let mode = editor.mode(screen);
    let title = if editor.editing.is_some() {
        "Edit theme"
    } else {
        "New theme"
    };
    let name = TextInput::new(&editor.name)
        .label("Theme name")
        .placeholder("My theme")
        .width(None)
        .autofocus()
        .on_edit(name_field)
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
    let mut body = vec![
        name,
        row()
            .key("theme-modes")
            .role("radiogroup")
            .label("Appearance")
            .gap(6.0)
            .child(appearance(Mode::Light, "Light"))
            .child(appearance(Mode::Dark, "Dark")),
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
    ];
    if advanced {
        for (group, roles) in GROUPS {
            body.push(
                text(group)
                    .key(format!("group-{group}"))
                    .font(TINY)
                    .color(look.muted),
            );
            let rows = roles.iter();
            body.extend(rows.filter_map(|(role, name)| color(look, editor, mode, role, name)));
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
        .child(act(
            look,
            "theme-editor-close".to_owned(),
            "Cancel",
            |app| {
                app.close_theme_editor();
            },
        ));
    let foot = row().key("theme-editor-foot").px(14.0).py(10.0).child(
        button("Save theme", ButtonVariant::Contrast)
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
            .on_escape(|app: &mut App, _: &mut Tx| app.close_theme_editor())
            .child(head)
            .child(
                col()
                    .key("theme-editor-body")
                    .scroll(ScrollSpec::default())
                    .min_h(0.0)
                    .px(14.0)
                    .py(4.0)
                    .gap(10.0)
                    .children(body),
            )
            .children(problem)
            .child(foot),
    )
}
