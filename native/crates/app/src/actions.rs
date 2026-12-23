//! The project's actions in the details card: the first one as a button, the others behind it, a
//! form for a new one, and what the one that was run prints.

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, TextInput};
use talia_native_client::Action;
use talia_native_client::shell::ProjectAction;
use talia_native_client::{RunView, Script};

use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::{icons, printed};

const NAME: &str = "action-name";
const COMMAND: &str = "action-command";

/// The form for a new action.
#[derive(Default)]
pub struct Form {
    pub name: rune::TextEdit,
    pub command: rune::TextEdit,
    /// What a press of Save found missing.
    pub missing: Option<&'static str>,
}

impl Main {
    /// The actions of the open thread's project.
    #[must_use]
    pub fn project_actions(&self) -> &[ProjectAction] {
        self.thread_row().map_or(&[], |thread| &thread.actions)
    }

    /// Runs the action at `index` in the open thread's folder.
    pub fn run_action(&mut self, index: usize) {
        let Some(thread) = self.thread_row() else {
            return;
        };
        let Some(action) = thread.actions.get(index) else {
            return;
        };
        let script = Script {
            thread: thread.id.clone(),
            name: action.name.clone(),
            command: action.command.clone(),
            cwd: thread.cwd.clone(),
            root: thread.root.clone(),
            worktree: thread.worktree,
        };
        self.actions_open = false;
        self.act(Action::Run(script));
    }

    /// Saves what the form says as a new action and puts the form away.
    pub fn save_action(&mut self) {
        let Some(form) = &mut self.action_form else {
            return;
        };
        let name = form.name.text.trim().to_owned();
        let command = form.command.text.trim().to_owned();
        form.missing = if name.is_empty() {
            Some("Name is required.")
        } else if command.is_empty() {
            Some("Command is required.")
        } else {
            None
        };
        if form.missing.is_some() {
            return;
        }
        let Some(thread) = self.thread_row() else {
            return;
        };
        let new = ProjectAction::new(&name, &command, &thread.actions);
        let project = thread.project_id.clone();
        let scripts = { thread.actions.iter() }
            .map(|action| action.raw.clone())
            .chain([new.raw])
            .collect();
        self.action_form = None;
        self.act(Action::SaveScripts { project, scripts });
    }

    fn form(&mut self) -> Option<&mut Form> {
        self.action_form.as_mut()
    }
}

fn form_field(app: &mut App, pick: fn(&mut Form) -> &mut rune::TextEdit) -> &mut rune::TextEdit {
    let form = match &mut app.screen {
        Screen::Main(main) => main.form(),
        Screen::Pairing(_) => None,
    };
    match form {
        Some(form) => pick(form),
        None => &mut app.nowhere,
    }
}

/// The rows of the card: the actions, the form, and the output of a run.
pub fn rows(look: &Look, main: &Main) -> Vec<El> {
    let Some(thread) = main.thread_row().filter(|thread| !thread.cwd.is_empty()) else {
        return Vec::new();
    };
    let mut rows = vec![head(look, main)];
    if main.actions_open {
        let others = thread.actions.iter().enumerate().skip(1);
        rows.extend(others.map(|(index, action)| other(look, index, action)));
        rows.push(
            entry(look, &icons::PLUS, "Add action")
                .key("add-action")
                .on_press(|app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.actions_open = false;
                        main.action_form = Some(Form::default());
                        tx.focus(NAME, true);
                    }
                }),
        );
    }
    if let Some(typed) = &main.action_form {
        rows.push(form(look, typed));
    }
    let run = main.view.run.as_deref();
    if let Some(run) = run.filter(|run| run.thread == thread.id) {
        rows.push(output(look, run));
    }
    rows
}

/// A row of the card that is pressed.
fn entry(look: &Look, sign: &'static rune::Icon, words: &str) -> El {
    row()
        .h(28.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .role("button")
        .focusable(true)
        .label(words)
        .hover_fill(look.hover)
        .child(icon(sign, 16.0).color(look.muted))
        .child(
            text(words)
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0)
                .truncate(),
        )
}

/// The first action, or the way to the first one.
fn head(look: &Look, main: &Main) -> El {
    let first = main.project_actions().first();
    let Some(first) = first else {
        let open = main.action_form.is_some();
        return entry(look, &icons::TERMINAL, "Add project action…")
            .key("add-first-action")
            .expanded(open)
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.action_form = match main.action_form {
                        Some(_) => None,
                        None => Some(Form::default()),
                    };
                    tx.focus(NAME, true);
                }
            })
            .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.muted));
    };
    let open = main.actions_open;
    let run = entry(look, &icons::PLAY, &first.name)
        .key("run-action")
        .label(format!("Run {}", first.name))
        .grow(1.0)
        .min_w(0.0)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.run_action(0);
            }
        });
    let more = el()
        .key("actions")
        .role("button")
        .focusable(true)
        .label("Script actions")
        .expanded(open)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.actions_open = !main.actions_open;
            }
        })
        .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.muted));
    row().child(run).child(more)
}

fn other(look: &Look, index: usize, action: &ProjectAction) -> El {
    entry(look, &icons::PLAY, &action.name)
        .key(format!("run-action-{index}"))
        .label(format!("Run {}", action.name))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.run_action(index);
            }
        })
}

fn form(look: &Look, typed: &Form) -> El {
    let input = |edit: &rune::TextEdit,
                 key: &str,
                 label: &str,
                 hint: &str,
                 pick: fn(&mut Form) -> &mut rune::TextEdit| {
        TextInput::new(edit)
            .label(label)
            .placeholder(hint)
            .width(None)
            .on_edit(move |app: &mut App| form_field(app, pick))
            .on_submit(|app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.save_action();
                }
            })
            .build(&look.kit)
            .key(key.to_owned())
    };
    let button = |words: &str, variant: ButtonVariant| Button::new(words).variant(variant);
    col()
        .key("action-form")
        .px(6.0)
        .py(6.0)
        .gap(6.0)
        .child(input(&typed.name, NAME, "Action name", "Test", |form| {
            &mut form.name
        }))
        .child(input(
            &typed.command,
            COMMAND,
            "Command",
            "cargo test",
            |form| &mut form.command,
        ))
        .children(typed.missing.map(|words| {
            row()
                .role("alert")
                .child(text(words).font(TINY).color(look.failed))
        }))
        .child(
            row()
                .key("action-buttons")
                .gap(8.0)
                .justify_end()
                .child(
                    button("Cancel", ButtonVariant::Ghost)
                        .on_press(|app: &mut App| {
                            if let Some(main) = app.main_mut() {
                                main.action_form = None;
                            }
                        })
                        .build(&look.kit)
                        .key("cancel-action"),
                )
                .child(
                    button("Save", ButtonVariant::Contrast)
                        .on_press(|app: &mut App| {
                            if let Some(main) = app.main_mut() {
                                main.save_action();
                            }
                        })
                        .build(&look.kit)
                        .key("save-action"),
                ),
        )
}

/// What the run prints, under its name.
fn output(look: &Look, run: &RunView) -> El {
    let state = if run.detail.running {
        "Terminal"
    } else {
        "Ended"
    };
    let close = el()
        .key("close-run")
        .role("button")
        .focusable(true)
        .label("Close terminal")
        .size(20.0, 20.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.act(Action::CloseRun);
            }
        })
        .child(icon(&icons::CLOSE, 12.0).color(look.muted));
    let head = row()
        .h(24.0)
        .gap(6.0)
        .items_center()
        .child(text(run.name.as_str()).font(TINY_MEDIUM).color(look.title))
        .child(text(state).font(TINY).color(look.muted).grow(1.0))
        .child(close);
    col()
        .key("run-output")
        .role("group")
        .label(format!("Output of {}", run.name))
        .px(10.0)
        .pb(6.0)
        .gap(4.0)
        .child(head)
        .children(printed::printed(look, Some(&run.detail)))
}
