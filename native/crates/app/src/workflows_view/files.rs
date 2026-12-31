//! The definition files (`WorkflowDefinitionEditor`): their list, and one in a code editor.

use rune::{El, KeyEvent, PointerPress, TextDecoration, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{CodeEditor, GutterMarker, MarkerTone, TextInput};
use talia_native_client::workflows::definitions::{self, Files, Problem};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use super::{empty, small_button};
use crate::app::workflows::Leave;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::keys;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::opened::opened_in_pane;
use crate::pane_view;
use crate::sign_in_view::button;

const EDITOR: &str = "definition-editor";

/// "Workflows / Definitions / file" in the page's header, and the open file's actions.
pub(super) fn header(look: &Look, main: &Main) -> Vec<El> {
    let crumb = |key: &str, label: &str, to: Option<Leave>| {
        let words = text(label.to_owned()).font(SMALL_MEDIUM);
        let Some(to) = to else {
            return words.color(look.title).key(key.to_owned());
        };
        row()
            .key(key.to_owned())
            .role("button")
            .focusable(true)
            .label(label.to_owned())
            .radius(4.0)
            .hover_fill(look.hover)
            .child(words.color(look.muted))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.leave_definition(to);
                }
            })
    };
    let slash = || text("/").font(SMALL).color(look.faint);
    let open = main.definition_file();
    let mut parts = vec![
        crumb("workflows-crumb", "Workflows", Some(Leave::Runs)),
        slash(),
        crumb(
            "definitions-crumb",
            "Definitions",
            open.map(|_| Leave::List),
        ),
    ];
    let Some(open) = open else {
        return parts;
    };
    parts.push(slash());
    parts.push(
        text(open.name.clone())
            .key("definition-title")
            .font(SMALL_MEDIUM)
            .color(look.title)
            .truncate()
            .on_secondary_press(|app: &mut App, at: PointerPress, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.open_definition_menu(at);
                }
            }),
    );
    parts.push(el().grow(1.0));
    parts.extend(main.definition_status().map(|status| {
        text(status)
            .key("definition-status")
            .role("status")
            .font(TINY)
            .color(look.muted)
    }));
    // One file the server was pointed at cannot be taken away, nor one not saved yet.
    let removable = main
        .definitions()
        .is_some_and(|files| !files.single && files.file(&open.name).is_some());
    let busy = main.definition_busy();
    parts.extend(removable.then(|| {
        button(
            look,
            "definition-delete",
            "Delete",
            Variant::Ghost,
            busy,
            |main| main.ask_delete_definition(),
        )
    }));
    parts.push(button(
        look,
        "definition-save",
        "Save",
        Variant::Default,
        busy || main.definitions_reading() || !main.definition_dirty(),
        |main| main.save_definition(),
    ));
    parts
}

pub(super) fn view(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let Some(files) = main.definitions() else {
        return match main.definitions_error() {
            Some(error) => empty(look, "Could not read the workflow files", error),
            None => empty(look, "Loading the workflow files…", "").role("status"),
        };
    };
    match main.definition_file() {
        Some(_) => editor(app, main, dark, files),
        None => list(look, main, files),
    }
}

/// A problem of the open file that names a line: a press goes there.
fn at_line(look: &Look, key: &str, index: usize, problem: &Problem) -> El {
    let words = text(problem.said()).font(TINY).color(look.text).wrap();
    let Some(line) = problem.line else {
        return words;
    };
    row()
        .key(format!("{key}-{index}"))
        .role("button")
        .focusable(true)
        .label(problem.said())
        .help("Go to the line")
        .radius(4.0)
        .hover_fill(look.hover)
        .child(words.grow(1.0).min_w(0.0))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.go_to_definition_line(line);
                pane_view::focus_now(main, tx, EDITOR, false);
            }
        })
}

/// What is wrong, under its title. `open`: these are of the file in the editor.
fn problems(look: &Look, key: &str, title: &str, problems: &[Problem], open: bool) -> El {
    col()
        .key(key.to_owned())
        .role("alert")
        .px(16.0)
        .py(8.0)
        .gap(2.0)
        .max_h(160.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .fill(look.failed.alpha(0.06))
        .child(text(title.to_owned()).font(TINY_MEDIUM).color(look.failed))
        .children(
            problems
                .iter()
                .enumerate()
                .map(|(index, problem)| {
                    if open {
                        at_line(look, key, index, problem)
                    } else {
                        text(problem.said()).font(TINY).color(look.text).wrap()
                    }
                })
                .collect::<Vec<_>>(),
        )
}

/// The wavy lines and the signs beside the numbers, at the lines the problems name.
fn marked(look: &Look, editor: CodeEditor, source: &str, problems: &[Problem]) -> CodeEditor {
    let lines: Vec<_> = (problems.iter())
        .filter_map(|problem| {
            let line = problem.line?;
            let range = definitions::line_range(source, line)?;
            Some((line, range, problem.message.clone()))
        })
        .collect();
    let under = (lines.iter()).map(|(_, range, _)| {
        TextDecoration::underline(range.clone())
            .wavy()
            .color(look.failed)
    });
    let signs = lines
        .iter()
        .enumerate()
        .filter_map(|(index, (line, _, message))| {
            let at = usize::try_from(*line).ok()?.checked_sub(1)?;
            let sign = GutterMarker::new(format!("problem-{index}"), at, &icons::CIRCLE_DOT);
            Some(
                sign.tone(MarkerTone::Danger)
                    .label(message.clone())
                    .help(message.clone()),
            )
        });
    editor.text_decorations(under).markers(signs)
}

/// What stands above the list and above the editor.
fn strips(look: &Look, main: &Main, files: &Files) -> Vec<El> {
    let mut strips = Vec::new();
    strips.extend(main.definitions_error().map(|error| {
        let error = Problem {
            message: error.to_owned(),
            line: None,
        };
        problems(
            look,
            "definitions-unread",
            "Could not read the workflow files",
            &[error],
            false,
        )
    }));
    if let Some(said) = main.delete_said() {
        let title = if said.unanswered {
            "No answer came; it may have been done."
        } else if said.gone {
            "Deleted, but what runs has not caught up yet."
        } else {
            "Not deleted. Nothing changed on the server."
        };
        strips.push(problems(
            look,
            "definition-delete-said",
            title,
            &said.problems,
            false,
        ));
    } else if !files.problems.is_empty() {
        strips.push(problems(
            look,
            "definitions-problems",
            "These files do not fit together. What ran before keeps running.",
            &files.problems,
            false,
        ));
    }
    strips
}

fn list(look: &Look, main: &Main, files: &Files) -> El {
    let about = format!(
        "Every file in {} defines workflows. A change to one is picked up without a restart.",
        files.directory
    );
    let new = (!files.single).then(|| match main.definition_naming() {
        None => small_button(look, "definition-new", "New file", |main| {
            main.name_definition(true);
        }),
        Some(name) => naming(look, name),
    });
    let rows = files.files.iter().map(|file| {
        let name = file.name.clone();
        let defines = if file.workflows.is_empty() {
            "Defines no workflows".to_owned()
        } else {
            file.workflows.join(", ")
        };
        let row = row()
            .key(format!("definition-{}", file.name))
            .role("button")
            .focusable(true)
            .label(file.name.clone())
            .px(16.0)
            .py(10.0)
            .gap(12.0)
            .items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .hover_fill(look.hover)
            .child(icon(&icons::FILE, 16.0).color(look.muted))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(
                        text(file.name.clone())
                            .font(SMALL.mono())
                            .color(look.text)
                            .truncate(),
                    )
                    .child(text(defines).font(TINY).color(look.muted).truncate()),
            )
            .children(
                (!file.problems.is_empty())
                    .then(|| text("Does not load").font(TINY_MEDIUM).color(look.failed)),
            )
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_definition(&name);
                }
            });
        col()
            .key(format!("item:{}", file.name))
            .role("listitem")
            .child(row)
    });
    let held = if files.files.is_empty() {
        col().padding(24.0).items_center().child(
            text(
                "No workflows yet. Make the first file here, or ask an agent to write one in \
                 that folder.",
            )
            .font(SMALL)
            .color(look.muted)
            .wrap(),
        )
    } else {
        col()
            .role("list")
            .label("Definition files")
            .children(rows.collect::<Vec<_>>())
    };
    col()
        .key("definitions")
        .grow(1.0)
        .min_h(0.0)
        .children(strips(look, main, files))
        .child(
            col()
                .key("definitions-scroll")
                .grow(1.0)
                .min_h(0.0)
                .padding(20.0)
                .items_center()
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .max_w(760.0)
                        .gap(12.0)
                        .child(
                            row()
                                .gap(12.0)
                                .items_start()
                                .child(
                                    text(about)
                                        .font(TINY)
                                        .color(look.muted)
                                        .wrap()
                                        .grow(1.0)
                                        .min_w(0.0),
                                )
                                .children(new),
                        )
                        .child(
                            held.radius(values::ROW_CARD)
                                .border(1.0, look.line)
                                .clip_rounded(values::ROW_CARD),
                        ),
                ),
        )
}

/// The name of a new file, being written.
fn naming(look: &Look, name: &TextEdit) -> El {
    let field = TextInput::new(name)
        .label("File name")
        .placeholder("release.ts")
        .height(28.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => main.naming_mut(),
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.create_definition();
            }
        })
        .build(&look.kit)
        .key("definition-name");
    let field = opened_in_pane(field, "definition-name");
    row()
        .gap(6.0)
        .items_center()
        .child(field)
        .child(
            Button::new("Create")
                .variant(Variant::Secondary)
                .size(Size::Micro)
                // An empty name makes no file.
                .disabled(definitions::file_name(&name.text).is_none())
                .build(look.paint())
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.create_definition();
                    }
                })
                .key("definition-create"),
        )
        .child(small_button(look, "definition-new-no", "Cancel", |main| {
            main.name_definition(false);
        }))
}

fn editor(app: &App, main: &Main, dark: bool, files: &Files) -> El {
    let look = app.look(dark);
    let (Some(open), Some(draft)) = (main.definition_file(), main.definition_editor()) else {
        return el();
    };
    let mut above = strips(look, main, files);
    if main.definition_stale() {
        above.push(
            row()
                .key("definition-stale")
                .role("status")
                .px(16.0)
                .py(6.0)
                .gap(8.0)
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
                .fill(look.waiting.alpha(0.08))
                .child(
                    text("The file changed on disk while you were editing. Saving replaces that change.")
                        .font(TINY)
                        .color(look.text)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(button(
                    look,
                    "definition-adopt",
                    "Load the file and drop my changes",
                    Variant::Secondary,
                    main.definition_saving(),
                    |main| main.adopt_definition(),
                )),
        );
    }
    let on_disk = files
        .file(&open.name)
        .map_or(&[][..], |file| &file.problems[..]);
    if !on_disk.is_empty() && open.problems.is_empty() {
        above.push(problems(
            look,
            "definition-unloaded",
            "The file on disk does not load. The last version that did keeps running.",
            on_disk,
            true,
        ));
    }
    if !open.problems.is_empty() {
        let title = if open.written {
            "Saved, but it does not run yet."
        } else {
            "Not saved. Nothing changed on the server."
        };
        above.push(problems(
            look,
            "definition-problems",
            title,
            &open.problems,
            true,
        ));
    }
    if open.unanswered() {
        above.push(problems(
            look,
            "definition-unanswered",
            "No answer came; it may have been done.",
            &[],
            false,
        ));
    }
    if let Some(failure) = &open.failure {
        let failure = Problem {
            message: failure.clone(),
            line: None,
        };
        above.push(problems(
            look,
            "definition-failure",
            "Could not save",
            &[failure],
            false,
        ));
    }
    let code = CodeEditor::new(draft)
        .label(open.name.clone())
        .language("typescript")
        .syntax_theme(look.syntax_theme())
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => main.editor_mut(),
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_key(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let save = keys::letter(event) == Some('s') && (event.mods.cmd || event.mods.ctrl);
            if save && let Some(main) = app.main_mut() {
                main.save_definition();
            }
            save
        })
        .reveal_caret_on_focus(true);
    // What the file on disk says of its lines fits only while the editor holds that text.
    let listed = if !open.problems.is_empty() {
        &open.problems[..]
    } else if main.definition_dirty() {
        &[]
    } else {
        on_disk
    };
    let code = marked(look, code, &draft.text, listed)
        .build(&look.kit)
        .data(crate::broadcast_view::Mask::Written)
        .key(EDITOR);
    col()
        .grow(1.0)
        .min_h(0.0)
        .children(above)
        .child(code.grow(1.0).min_h(0.0))
}
