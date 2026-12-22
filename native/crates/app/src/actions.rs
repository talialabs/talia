//! The project's actions in the details card: the first one as a button, the others behind it, a
//! form for a new one, and what the one that was run prints.

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, TextInput};
use serde_json::Value;
use talia_native_client::places::actions::{self, Offered};
use talia_native_client::shell::ProjectAction;
use talia_native_client::{Action, Call, RunView, Script, file_link, settings};

use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::{icons, printed};

const NAME: &str = "action-name";
const COMMAND: &str = "action-command";

/// The form for a new action, or for one there is.
#[derive(Default)]
pub struct Form {
    pub name: rune::TextEdit,
    pub command: rune::TextEdit,
    /// It runs by itself when a thread gets a worktree.
    pub setup: bool,
    /// The id of the action that is being changed.
    pub editing: Option<String>,
    /// The user is asked whether to delete it.
    pub deleting: bool,
    /// What a press of Save found missing.
    pub missing: Option<&'static str>,
}

impl Main {
    /// The actions of the open thread's project: those the settings give it.
    #[must_use]
    pub fn project_actions(&self) -> Vec<ProjectAction> {
        self.thread_row().map_or_else(Vec::new, |thread| {
            let settings = &self.server_config().value()["settings"];
            actions::resolve(settings, &thread.project_id, &thread.actions)
        })
    }

    /// Runs the action at `index` in the open thread's folder.
    pub fn run_action(&mut self, index: usize) {
        let mut listed = self.project_actions();
        let Some(thread) = self.thread_row() else {
            return;
        };
        if index >= listed.len() {
            return;
        }
        let action = listed.swap_remove(index);
        let script = Script {
            thread: thread.id.clone(),
            name: action.name,
            command: action.command,
            cwd: thread.cwd.clone(),
            root: thread.root.clone(),
            worktree: thread.worktree,
        };
        self.actions_open = false;
        self.act(Action::Run(script));
    }

    /// Opens or closes the list of actions.
    pub fn toggle_actions(&mut self) {
        self.actions_open = !self.actions_open;
        if self.actions_open {
            self.read_offered();
        }
    }

    /// Opens the form for a new action, or puts away the one that is open.
    pub fn toggle_new_action(&mut self) {
        self.action_form = match self.action_form {
            Some(_) => None,
            None => Some(Form::default()),
        };
        if self.action_form.is_some() {
            self.read_offered();
        }
    }

    /// Opens the form of the action at `index`.
    pub fn edit_action(&mut self, index: usize) {
        let listed = self.project_actions();
        let Some(action) = listed.get(index) else {
            return;
        };
        self.actions_open = false;
        self.action_form = Some(Form {
            name: rune::TextEdit::new(&action.name),
            command: rune::TextEdit::new(&action.command),
            setup: action.raw["runOnWorktreeCreate"] == true,
            editing: action.raw["id"].as_str().map(str::to_owned),
            ..Form::default()
        });
    }

    /// Saves what the form says and puts the form away.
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
        let (setup, editing) = (form.setup, form.editing.clone());
        let listed = self.project_actions();
        let saved = match editing {
            Some(id) => {
                // Another window can have deleted it since the form opened.
                let Some(action) = listed.iter().find(|one| one.raw["id"] == *id) else {
                    self.notice = Some(save_failed("Script not found."));
                    return;
                };
                actions::edited(&action.raw, &name, &command, setup)
            }
            None => {
                let mut taken = actions::everywhere(&self.server_config().value()["settings"]);
                taken.extend(listed.iter().cloned());
                let new = ProjectAction::new(&name, &command, &taken);
                actions::edited(&new.raw, &name, &command, setup)
            }
        };
        self.save_actions(&actions::with(&listed, &saved));
    }

    /// The user agreed to delete the action of the form.
    pub fn delete_action(&mut self) {
        let form = self.action_form.as_ref();
        let Some(id) = form.and_then(|form| form.editing.clone()) else {
            return;
        };
        let list = actions::without(&self.project_actions(), &id);
        self.save_actions(&list);
    }

    fn save_actions(&mut self, list: &[Value]) {
        let Some(thread) = self.thread_row() else {
            return;
        };
        let call = actions::save(
            &self.server_config().value()["settings"],
            &thread.project_id,
            list,
        );
        self.action_form = None;
        self.call(call, |main, answer| match answer {
            Ok(settings) => main.settings_saved(settings),
            Err(refusal) => main.notice = Some(save_failed(&refusal.text)),
        });
    }

    /// Reads the `t3.json` of the open thread's folder again.
    fn read_offered(&mut self) {
        let Some(cwd) = self.thread_row().map(|thread| thread.cwd.clone()) else {
            return;
        };
        if cwd.is_empty() {
            return;
        }
        let call: Call = file_link::read(&cwd, actions::FILE);
        self.call(call, move |main, answer| {
            let contents = answer.as_ref().ok().and_then(file_link::contents);
            // A file that is not there, or of which only the beginning came, offers nothing.
            let offered = contents.filter(|(_, cut)| !cut);
            let offered = offered.map_or_else(Vec::new, |(text, _)| actions::offered(text));
            main.places.offered = (cwd, offered);
        });
    }

    /// What the `t3.json` of the folder has that the project does not.
    #[must_use]
    pub fn offered_actions(&self) -> Vec<Offered> {
        let (cwd, offered) = &self.places.offered;
        if self.thread_row().is_none_or(|thread| thread.cwd != *cwd) {
            return Vec::new();
        }
        let listed = self.project_actions();
        let new = actions::importable(offered, &listed);
        new.into_iter().cloned().collect()
    }

    /// Takes the offer at `index` into the project's actions.
    pub fn import_action(&mut self, index: usize) {
        let offered = self.offered_actions();
        let Some(offer) = offered.get(index) else {
            return;
        };
        let listed = self.project_actions();
        let mut taken = actions::everywhere(&self.server_config().value()["settings"]);
        taken.extend(listed.iter().cloned());
        let list = actions::with(&listed, &offer.action(&taken));
        self.actions_open = false;
        self.save_actions(&list);
    }

    fn form(&mut self) -> Option<&mut Form> {
        self.action_form.as_mut()
    }
}

fn save_failed(why: &str) -> String {
    format!("Failed to save project actions: {why}")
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
    let listed = main.project_actions();
    let mut rows = vec![head(look, main, listed.first())];
    if main.actions_open {
        let all = listed.iter().enumerate();
        rows.extend(all.map(|(index, action)| other(look, index, action)));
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
    // Under the list, or under the way to a first action.
    let first = listed.is_empty() && main.action_form.is_some();
    if main.actions_open || first {
        rows.extend(offers(look, &main.offered_actions()));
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

/// The actions of the repository's `t3.json` that can be taken in.
fn offers(look: &Look, offered: &[Offered]) -> Vec<El> {
    let heading = (!offered.is_empty()).then(|| {
        row()
            .h(22.0)
            .px(10.0)
            .items_center()
            .child(text("From t3.json").font(TINY).color(look.muted))
    });
    let entries = offered.iter().enumerate().map(|(index, offer)| {
        entry(look, &icons::PLAY, &offer.name)
            .key(format!("import-action-{index}"))
            .label(format!("Import {}", offer.name))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.import_action(index);
                }
            })
            .child(text("Import").font(TINY).color(look.muted))
    });
    heading.into_iter().chain(entries).collect()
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
            text(words.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0)
                .truncate(),
        )
}

/// The first action, or the way to the first one.
fn head(look: &Look, main: &Main, first: Option<&ProjectAction>) -> El {
    let Some(first) = first else {
        let open = main.action_form.is_some();
        return entry(look, &icons::TERMINAL, "Add project action…")
            .key("add-first-action")
            .expanded(open)
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.toggle_new_action();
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
    let more = small("actions", "Script actions", &icons::CHEVRON_DOWN, look)
        .expanded(open)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_actions();
            }
        });
    row().child(run).child(more)
}

/// A button that is only a sign.
fn small(key: &str, name: &str, sign: &'static rune::Icon, look: &Look) -> El {
    el().key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(name)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
}

fn other(look: &Look, index: usize, action: &ProjectAction) -> El {
    let setup = action.raw["runOnWorktreeCreate"] == true;
    let words = if setup {
        format!("{} (setup)", action.name)
    } else {
        action.name.clone()
    };
    let run = entry(look, &icons::PLAY, &words)
        .key(format!("run-action-{index}"))
        .label(format!("Run {}", action.name))
        .grow(1.0)
        .min_w(0.0)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.run_action(index);
            }
        });
    let edit = small(
        &format!("edit-action-{index}"),
        &format!("Edit {}", action.name),
        &icons::PENCIL,
        look,
    )
    .on_press(move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.edit_action(index);
            tx.focus(NAME, true);
        }
    });
    row().child(run).child(edit)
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
    if typed.deleting {
        return question(look, &typed.name.text);
    }
    let setup = Checkbox::new(typed.setup)
        .label("Run automatically on worktree creation")
        .wrap()
        .on_toggle(|app: &mut App| {
            if let Some(form) = app.main_mut().and_then(Main::form) {
                form.setup = !form.setup;
            }
        })
        .build(&look.kit)
        .key("action-setup");
    let delete = typed.editing.is_some().then(|| {
        button("Delete", ButtonVariant::Danger)
            .on_press(|app: &mut App| {
                if let Some(form) = app.main_mut().and_then(Main::form) {
                    form.deleting = true;
                }
            })
            .build(&look.kit)
            .key("delete-action")
    });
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
        .child(setup)
        .children(typed.missing.map(|words| {
            row()
                .role("alert")
                .child(text(words).font(TINY).color(look.failed))
        }))
        .child(
            row()
                .gap(8.0)
                .children(delete)
                .child(el().grow(1.0))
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

/// What the user is asked before an action goes.
fn question(look: &Look, name: &str) -> El {
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|app: &mut App| {
            if let Some(form) = app.main_mut().and_then(Main::form) {
                form.deleting = false;
            }
        })
        .build(&look.kit)
        .key("keep-action");
    let confirm = Button::new("Delete action")
        .variant(ButtonVariant::Danger)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.delete_action();
            }
        })
        .build(&look.kit)
        .key("confirm-delete-action");
    col()
        .key("action-question")
        .px(10.0)
        .py(6.0)
        .gap(4.0)
        .child(
            text(format!("Delete action \"{name}\"?"))
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .child(
            text("This action cannot be undone.")
                .font(TINY)
                .color(look.muted),
        )
        .child(
            row()
                .pt(4.0)
                .gap(8.0)
                .justify_end()
                .child(cancel)
                .child(confirm),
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
