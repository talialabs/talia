//! The project's actions in the details card: the one run last as a button, all of them behind it,
//! the form of one, the question before it is deleted, and what the one that was run prints.

use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, TextInput};
use serde_json::Value;
use talia_native_client::places::actions::{self, Draft, Offered};
use talia_native_client::shell::ProjectAction;
use talia_native_client::{Action, Call, NOT_CONNECTED, NOT_REACHED, RunView, Script, file_link};

use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::{icons, printed};

const NAME: &str = "action-name";
const COMMAND: &str = "action-command";
/// No button of a question answers sooner, so that a double click cannot answer it.
const DOUBLE_CLICK: f64 = 0.5;

/// The form for a new action, or for one there is.
#[derive(Default)]
pub struct Form {
    /// Which of the forms that were opened this is.
    number: u64,
    /// The project it was opened for.
    project: String,
    pub name: rune::TextEdit,
    pub command: rune::TextEdit,
    /// It runs by itself when a thread gets a worktree, and the agent waits for it.
    pub setup: bool,
    pub wait: bool,
    pub on_settle: bool,
    pub stop_on_settle: bool,
    /// The id of the action that is being changed, and its name as saved.
    pub editing: Option<(String, String)>,
    /// The user is asked whether to delete it.
    pub deleting: bool,
    /// When that question came up.
    asked: Option<f64>,
    saving: bool,
    /// What a press of Save found missing, or what the server said against it.
    pub problem: Option<String>,
}

/// What a change of the list was, to say what failed.
enum Change {
    /// The form of this number.
    Form(u64),
    Delete,
    Import(String),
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

    /// The one of them that stands for the list.
    fn primary_action(&self, listed: &[ProjectAction]) -> Option<usize> {
        let project = &self.thread_row()?.project_id;
        let last = self.places.last_run.get(project).map(String::as_str);
        actions::primary(listed, last)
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
        let project = thread.project_id.clone();
        let id = action.id().to_owned();
        let script = Script {
            thread: thread.id.clone(),
            stop_on_settle: action.raw["stopOnSettle"] == true,
            name: action.name,
            command: action.command,
            cwd: thread.cwd.clone(),
            root: thread.root.clone(),
            worktree: thread.worktree,
        };
        self.places.last_run.insert(project, id);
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
        if self.action_form.take().is_none() {
            self.open_form(Form::default());
        }
    }

    fn open_form(&mut self, mut form: Form) {
        let Some(thread) = self.thread_row() else {
            return;
        };
        form.project = thread.project_id.clone();
        self.places.action_forms += 1;
        form.number = self.places.action_forms;
        self.actions_open = false;
        self.action_form = Some(form);
    }

    /// Opens the form of the action at `index`.
    pub fn edit_action(&mut self, index: usize) {
        let listed = self.project_actions();
        let Some(action) = listed.get(index) else {
            return;
        };
        let draft = Draft::of(action);
        self.open_form(Form {
            name: rune::TextEdit::new(&draft.name),
            command: rune::TextEdit::new(&draft.command),
            setup: draft.setup,
            wait: draft.wait,
            on_settle: draft.on_settle,
            stop_on_settle: draft.stop_on_settle,
            editing: Some((action.id().to_owned(), draft.name)),
            ..Form::default()
        });
    }

    /// The form, while the project it was opened for is the open one.
    #[must_use]
    pub fn shown_form(&self) -> Option<&Form> {
        let project = &self.thread_row()?.project_id;
        let form = self.action_form.as_ref();
        form.filter(|form| form.project == *project)
    }

    /// Saves what the form says. The form goes when the server has taken it.
    pub fn save_action(&mut self) {
        if self.places.saving_actions || self.shown_form().is_none() {
            return;
        }
        let listed = self.project_actions();
        let mut taken = actions::everywhere(&self.server_config().value()["settings"]);
        taken.extend(listed.iter().cloned());
        let Some(form) = &mut self.action_form else {
            return;
        };
        let draft = Draft {
            name: form.name.text.trim().to_owned(),
            command: form.command.text.trim().to_owned(),
            setup: form.setup,
            wait: form.wait,
            on_settle: form.on_settle,
            stop_on_settle: form.stop_on_settle,
        };
        form.problem = if draft.name.is_empty() {
            Some("Name is required.".to_owned())
        } else if draft.command.is_empty() {
            Some("Command is required.".to_owned())
        } else {
            None
        };
        if form.problem.is_some() {
            return;
        }
        let before = match &form.editing {
            Some((id, _)) => match listed.iter().find(|one| one.id() == id) {
                Some(action) => action.raw.clone(),
                // Another window deleted it since the form opened.
                None => {
                    form.problem = Some("Script not found.".to_owned());
                    return;
                }
            },
            None => ProjectAction::new(&draft.name, &draft.command, &taken).raw,
        };
        form.saving = true;
        let number = form.number;
        let list = actions::with(&listed, &draft.over(&before));
        self.save_actions(&list, Change::Form(number));
    }

    /// Asks whether to delete the action of the form.
    pub fn ask_delete_action(&mut self) {
        if let Some(form) = &mut self.action_form
            && form.editing.is_some()
        {
            form.deleting = true;
            form.asked = None;
        }
    }

    pub fn keep_action(&mut self) {
        if let Some(form) = &mut self.action_form {
            form.deleting = false;
        }
    }

    /// The user agreed to delete the action of the form.
    pub fn delete_action(&mut self) {
        if self.places.saving_actions {
            return;
        }
        let asked = self.shown_form().filter(|form| form.deleting);
        let Some((id, _)) = asked.and_then(|form| form.editing.clone()) else {
            return;
        };
        let list = actions::without(&self.project_actions(), &id);
        self.action_form = None;
        self.save_actions(&list, Change::Delete);
    }

    fn save_actions(&mut self, list: &[Value], change: Change) {
        let Some(thread) = self.thread_row() else {
            return;
        };
        let call = actions::save(
            &self.server_config().value()["settings"],
            &thread.project_id,
            list,
        );
        self.places.saving_actions = true;
        self.call(call, move |main, answer| {
            main.places.saving_actions = false;
            let form = main.action_form.as_mut();
            let form = form
                .filter(|form| matches!(&change, Change::Form(number) if *number == form.number));
            match answer {
                Ok(settings) => {
                    if form.is_some() {
                        main.action_form = None;
                    }
                    main.settings_saved(settings);
                }
                Err(refusal) => {
                    let why = if refusal.tag == NOT_REACHED && refusal.text != NOT_CONNECTED {
                        "No answer from the server; the change may have been saved.".to_owned()
                    } else {
                        refusal.text
                    };
                    // The form says it where it is still there, else a line at the top.
                    if let Some(form) = form {
                        form.saving = false;
                        form.problem = Some(why);
                        return;
                    }
                    main.notice = Some(match change {
                        Change::Form(_) => format!("Failed to save action: {why}"),
                        Change::Delete => format!("Could not delete action: {why}"),
                        Change::Import(name) => format!("Failed to import {name}: {why}"),
                    });
                }
            }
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

    /// Takes the offer that has this name and command into the project's actions. The file can
    /// have changed since the list was drawn, so a place in it would not do.
    pub fn import_action(&mut self, name: &str, command: &str) {
        if self.places.saving_actions {
            return;
        }
        let offered = self.offered_actions();
        let found = offered
            .iter()
            .find(|offer| offer.name == name && offer.command == command);
        let Some(offer) = found else {
            return;
        };
        let listed = self.project_actions();
        let mut taken = actions::everywhere(&self.server_config().value()["settings"]);
        taken.extend(listed.iter().cloned());
        let list = actions::with(&listed, &offer.action(&taken));
        self.actions_open = false;
        self.save_actions(&list, Change::Import(offer.name.clone()));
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
    let listed = main.project_actions();
    let primary = main.primary_action(&listed);
    let mut rows = vec![head(look, main, primary.map(|at| (at, &listed[at])))];
    if main.actions_open {
        let all = listed.iter().enumerate();
        rows.extend(all.map(|(index, action)| other(look, index, action)));
        rows.extend(offers(look, &main.offered_actions()));
        rows.push(
            entry(look, &icons::PLUS, "Add project action…", None)
                .key("add-action")
                .on_press(|app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.action_form = None;
                        main.toggle_new_action();
                        tx.focus(NAME, true);
                    }
                }),
        );
    }
    if let Some(typed) = main.shown_form() {
        rows.push(form(look, typed, main.places.saving_actions));
    }
    let run = main.view.run.as_deref();
    if let Some(run) = run.filter(|run| run.thread == thread.id) {
        rows.push(output(look, run));
    }
    rows
}

/// The actions of the repository's `t3.json` that can be taken in, with what each would run.
fn offers(look: &Look, offered: &[Offered]) -> Vec<El> {
    let heading = (!offered.is_empty()).then(|| {
        row()
            .key("offered-actions")
            .h(22.0)
            .px(10.0)
            .items_center()
            .child(text("From t3.json").font(TINY).color(look.muted))
    });
    let entries = offered.iter().enumerate().map(|(index, offer)| {
        let (name, command) = (offer.name.clone(), offer.command.clone());
        entry(look, &icons::PLAY, &offer.label(), Some(&offer.command))
            .key(format!("import-action-{index}"))
            .label(format!("Import {}: {}", offer.name, offer.command))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.import_action(&name, &command);
                }
            })
            .child(text("Import").font(TINY).color(look.muted))
    });
    heading.into_iter().chain(entries).collect()
}

/// A row of the card that is pressed, with the command it is about under its words.
fn entry(look: &Look, sign: &'static rune::Icon, words: &str, command: Option<&str>) -> El {
    let words_and_command = col()
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(words.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
        // All of it: what a press would start is not to be cut off.
        .children(
            command.map(|command| text(command.to_owned()).font(TINY).color(look.muted).wrap()),
        );
    row()
        .min_h(28.0)
        .py(if command.is_some() { 4.0 } else { 0.0 })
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
        .child(words_and_command)
}

/// The action that stands for the list, or the way to a new one, and what opens the list.
fn head(look: &Look, main: &Main, first: Option<(usize, &ProjectAction)>) -> El {
    let run = match first {
        Some((index, action)) => entry(look, &icons::PLAY, &action.name, Some(&action.command))
            .key("run-action")
            .label(format!("Run {}", action.name))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.run_action(index);
                }
            }),
        None => entry(look, &icons::TERMINAL, "Add project action…", None)
            .key("add-first-action")
            .expanded(main.action_form.is_some())
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.toggle_new_action();
                    tx.focus(NAME, true);
                }
            }),
    };
    let more = small("actions", "Project actions", &icons::CHEVRON_DOWN, look)
        .expanded(main.actions_open)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_actions();
            }
        });
    // Keyed, as every row here: rows above this one come when git has answered, and a press on a
    // row that is known by its place is lost then.
    row()
        .key("actions-head")
        .items_center()
        .child(run.grow(1.0).min_w(0.0))
        .child(more)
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
    let run = entry(look, &icons::PLAY, &action.label(), Some(&action.command))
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
    row()
        .key(format!("action-row-{index}"))
        .items_center()
        .child(run)
        .child(edit)
}

fn form(look: &Look, typed: &Form, saving: bool) -> El {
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
    let check = |key: &str, label: &str, on: bool, turn: fn(&mut Form)| {
        Checkbox::new(on)
            .label(label)
            .wrap()
            .on_toggle(move |app: &mut App| {
                if let Some(form) = app.main_mut().and_then(Main::form) {
                    turn(form);
                }
            })
            .disabled(key == "action-wait" && !typed.setup)
            .build(&look.kit)
            .key(key.to_owned())
    };
    // Small: the card is narrow, and three of them stand side by side.
    let button = |words: &str, variant: ButtonVariant| {
        Button::new(words)
            .variant(variant)
            .control_size(ControlSize::Small)
    };
    let title = if typed.editing.is_some() {
        "Edit action"
    } else {
        "Add action"
    };
    let delete = typed.editing.is_some().then(|| {
        button("Delete", ButtonVariant::Danger)
            .disabled(saving)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.ask_delete_action();
                }
            })
            .build(&look.kit)
            .key("delete-action")
    });
    let save = match (typed.saving, typed.editing.is_some()) {
        (true, _) => "Saving…",
        (false, true) => "Save changes",
        (false, false) => "Save action",
    };
    col()
        .key("action-form")
        .px(6.0)
        .py(6.0)
        .gap(6.0)
        .child(text(title).font(SMALL_MEDIUM).color(look.title))
        .child(text("Name").font(TINY).color(look.muted))
        .child(input(&typed.name, NAME, "Name", "Test", |form| {
            &mut form.name
        }))
        .child(text("Command").font(TINY).color(look.muted))
        .child(input(
            &typed.command,
            COMMAND,
            "Command",
            "bun test",
            |form| &mut form.command,
        ))
        .child(check(
            "action-setup",
            "Run automatically on worktree creation",
            typed.setup,
            |form| form.setup = !form.setup,
        ))
        .child(check(
            "action-wait",
            "Wait for it to finish before the agent starts",
            typed.wait,
            |form| form.wait = !form.wait,
        ))
        .child(check(
            "action-on-settle",
            "Run in the thread's worktree when the thread settles",
            typed.on_settle,
            |form| form.on_settle = !form.on_settle,
        ))
        .child(check(
            "action-stop-on-settle",
            "Stop this action when the thread settles",
            typed.stop_on_settle,
            |form| form.stop_on_settle = !form.stop_on_settle,
        ))
        .children(typed.problem.as_ref().map(|words| {
            row()
                .role("alert")
                .label(words.as_str())
                .child(text(words.as_str()).font(TINY).color(look.failed).wrap())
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
                    button(save, ButtonVariant::Contrast)
                        .disabled(saving)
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

/// A button of the question.
fn answer(look: &Look, key: &str, words: &str, variant: ButtonVariant, press: fn(&mut Main)) -> El {
    Button::new(words)
        .variant(variant)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let (now, double_click) = (tx.clock(), tx.double_click_interval());
            let Some(main) = app.main_mut() else { return };
            let asked = main.action_form.as_ref().and_then(|form| form.asked);
            if asked.is_some_and(|asked| now - asked >= double_click.max(DOUBLE_CLICK)) {
                press(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
        .press_on_return()
}

/// What the user is asked before an action goes.
pub fn question(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let asked = main.shown_form().filter(|form| form.deleting);
    let Some((_, name)) = asked.and_then(|form| form.editing.as_ref()) else {
        return;
    };
    let look = &app.look(dark);
    let title = format!("Delete action \"{name}\"?");
    let card = col()
        .key("action-question")
        .role("alertdialog")
        .label(title.as_str())
        .w(420.0)
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            let now = tx.clock();
            if let Some(form) = app.main_mut().and_then(Main::form) {
                form.asked = Some(now);
            }
        })
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_action();
            }
        })
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(
            text("This action cannot be undone.")
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(
                    answer(
                        look,
                        "keep-action",
                        "Cancel",
                        ButtonVariant::Neutral,
                        Main::keep_action,
                    )
                    .autofocus(),
                )
                .child(answer(
                    look,
                    "confirm-delete-action",
                    "Delete action",
                    ButtonVariant::Danger,
                    Main::delete_action,
                )),
        );
    layer.push(
        col()
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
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
