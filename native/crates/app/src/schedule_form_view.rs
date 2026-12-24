//! The dialog of a scheduled task, new or edited, with the fields of the web app's.

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{ButtonVariant, Select, SelectOption, TextArea, TextInput};
use talia_native_client::catalog::{self, chosen};
use talia_native_client::schedule_form::{Mode, Place};
use talia_native_client::scheduled;
use talia_native_client::time::Millis;

use crate::app::schedule_form::{Editor, Field, List};
use crate::app::webhook::Hook;
use crate::app::{App, Main, Screen};
use crate::glance_view;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::opened::opened;
use crate::prose::Prose as _;
use crate::settings_page::{model_id, model_sign, models, of_account, picked, switch};
use crate::sign_in_view::{alert, button, form_over_window};
use crate::webhook_view;

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// Monday first, as the web app offers them.
const DAY_ORDER: [usize; 7] = [1, 2, 3, 4, 5, 6, 0];

/// The dialog, while it is open, with the lists that lie over it.
pub fn dialog(look: &Look, app: &App, main: &Main, window: (f32, f32)) -> Vec<El> {
    let now = app.now;
    let Some(editor) = main.task_editor() else {
        return Vec::new();
    };
    let mut layer = Vec::new();
    let title = if editor.form.editing().is_some() {
        "Edit scheduled task"
    } else {
        "New scheduled task"
    };
    let fields = col()
        .key("task-form-fields")
        .gap(14.0)
        .max_h((window.1 - 200.0).max(160.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(labelled(
            look,
            "Name",
            input(
                look,
                editor,
                Field::Title,
                "Name",
                "e.g. Check for Sentry issues",
            ),
        ))
        .child(labelled(look, "Prompt", prompt(look, editor)))
        .child(labelled(
            look,
            "Project",
            project(look, main, editor, &mut layer),
        ))
        .child(labelled(
            look,
            "Runs on",
            runs_on(look, app, main, editor, &mut layer),
        ))
        .child(workspace(look, editor))
        .child(labelled(
            look,
            "Model",
            model(look, main, editor, &mut layer),
        ))
        .child(schedule(look, main, editor, &mut layer, now));
    let gone = main.edited_task_is_gone();
    let problem = gone
        .then_some("This scheduled task no longer exists.")
        .or_else(|| editor.error());
    let content = col()
        .gap(14.0)
        .child(text(title).role("heading").font(TITLE).color(look.title))
        .child(fields)
        .children(problem.map(|problem| alert(look, problem)))
        .child(footer(look, editor, gone || !main.may_operate()).key("task-form-foot"));
    let mut all = vec![form_over_window(
        look,
        "task-form",
        560.0_f32.min(window.0 - 32.0),
        Main::close_task_editor,
        content,
    )];
    all.append(&mut layer);
    all.extend(webhook_view::rotate_question(look, editor, window));
    all
}

fn footer(look: &Look, editor: &Editor, gone: bool) -> El {
    let saving = editor.saving();
    let label = if editor.form.editing().is_some() {
        "Save task"
    } else {
        "Create task"
    };
    let mut enabled = switch(look, editor.form.enabled)
        .key("task-form-enabled")
        .label("Enabled");
    enabled = enabled.on_press(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.toggle_task_enabled();
        }
    });
    row()
        // By key: a problem said above it must not move its buttons.
        .key("task-form-buttons")
        .gap(8.0)
        .items_center()
        .child(enabled)
        .child(text("Enabled").font(SMALL_MEDIUM).color(look.muted))
        .child(el().grow(1.0))
        .child(button(
            look,
            "task-form-cancel",
            "Cancel",
            ButtonVariant::Neutral,
            saving,
            Main::close_task_editor,
        ))
        .child(button(
            look,
            "task-form-save",
            label,
            ButtonVariant::Contrast,
            saving || gone,
            Main::save_task,
        ))
}

pub(crate) fn labelled(look: &Look, label: &str, control: El) -> El {
    col()
        .gap(5.0)
        .child(text(label.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(control)
}

pub(crate) fn hint(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).wrap()
}

pub(crate) fn input(
    look: &Look,
    editor: &Editor,
    field: Field,
    label: &str,
    placeholder: &str,
) -> El {
    // A row that is gone is not drawn, so there is always a field to show.
    let Some(typed) = editor.field(field) else {
        return el();
    };
    let mut made = TextInput::new(typed);
    if field == Field::Hook(Hook::Secret) {
        made = made.secure();
    }
    let made = made
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_task();
            }
        })
        .on_edit(move |app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.task_editor_mut() {
                Some(editor) => editor.field_mut(field).unwrap_or(&mut app.nowhere),
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .key(field_key(field));
    // The title is the first field of the form that a press opened.
    if field == Field::Title {
        opened(made.prose(), field_key(field))
    } else {
        made
    }
}

fn field_key(field: Field) -> String {
    let key = match field {
        Field::Title => "task-form-title",
        Field::Prompt => "task-form-prompt",
        Field::Time => "task-form-time",
        Field::RunAt => "task-form-run-at",
        Field::Minutes => "task-form-minutes",
        Field::Base => "task-form-base",
        Field::Path => "task-form-path",
        Field::Hook(Hook::MaxAge) => "task-form-max-age",
        Field::Hook(Hook::ReplayKey) => "task-form-replay-key",
        Field::Hook(Hook::CoalesceKey) => "task-form-coalesce-key",
        Field::Hook(Hook::Window) => "task-form-window",
        Field::Hook(Hook::Header) => "task-form-header",
        Field::Hook(Hook::Prefix) => "task-form-prefix",
        Field::Hook(Hook::Secret) => "task-form-secret",
        Field::Hook(Hook::Path(row)) => return format!("task-form-path-{row}"),
        Field::Hook(Hook::Value(row)) => return format!("task-form-value-{row}"),
    };
    key.to_owned()
}

fn prompt(look: &Look, editor: &Editor) -> El {
    // The dialog always has a prompt.
    let Some(typed) = editor.field(Field::Prompt) else {
        return el();
    };
    TextArea::new(typed)
        .label("Prompt")
        .placeholder("What should the agent do each time this runs?")
        .width(None)
        .auto_grow(4, 8)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.task_editor_mut() {
                Some(editor) => editor.field_mut(Field::Prompt).unwrap_or(&mut app.nowhere),
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .prose()
        .key("task-form-prompt")
}

/// A select of the dialog.
pub(crate) fn select(
    editor: &Editor,
    (list, key, name): (List, &str, &'static str),
    options: Vec<SelectOption>,
    current: Option<String>,
    then: impl Fn(&mut Main, &str) + Clone + 'static,
) -> Select {
    Select::options(key, options)
        .label(name)
        .current(current.as_deref())
        .open(editor.open() == Some(list))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_task_list(list);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_task_list();
            }
        })
        .on_choose(move |app: &mut App, id, _| {
            if let Some(main) = app.main_mut() {
                main.close_task_list();
                then(main, id);
            }
        })
}

/// The machine the task is made on and then runs on, unattended. A new task can be given to any
/// machine that is connected.
fn runs_on(look: &Look, app: &App, main: &Main, editor: &Editor, layer: &mut Vec<El>) -> El {
    let name = main.environment.clone();
    let sign = glance_view::machine(look, main.server_config().machine());
    let machines = app.task_machines(main);
    if editor.form.editing().is_some() || editor.saving() || machines.len() < 2 {
        return row()
            .key("task-form-machine")
            .label(format!("Runs on: {name}"))
            .gap(8.0)
            .items_center()
            .child(sign)
            .child(text(name).font(SMALL).color(look.text).truncate());
    }
    let options = (machines.into_iter())
        .map(|one| SelectOption::new(one.environment, one.label))
        .collect();
    let picker = select(
        editor,
        (List::Machine, "task-form-machine", "Runs on"),
        options,
        Some(app.fronted().to_owned()),
        |_, _| (),
    )
    .leading(sign)
    .on_choose(|app: &mut App, id, tx| {
        if let Some(main) = app.main_mut() {
            main.close_task_list();
        }
        app.move_new_task(id, tx);
    });
    row().child(picker.build(&look.kit, layer))
}

fn project(look: &Look, main: &Main, editor: &Editor, layer: &mut Vec<El>) -> El {
    // Pinned first. The chosen project stays listed after it is archived.
    let mut projects: Vec<_> = (main.view.shell.projects.iter())
        .filter(|one| !one.archived || one.id == editor.form.project)
        .collect();
    projects.sort_by_key(|one| !one.pinned);
    let options: Vec<SelectOption> = (projects.into_iter())
        .map(|one| SelectOption::new(one.id.clone(), one.title.clone()))
        .collect();
    let picker = select(
        editor,
        (List::Project, "task-form-project", "Project"),
        options,
        Some(editor.form.project.clone()),
        Main::choose_task_project,
    );
    row().child(
        picker
            .placeholder("Select a project")
            .build(&look.kit, layer),
    )
}

/// The model, and its effort if it has one.
fn model(look: &Look, main: &Main, editor: &Editor, layer: &mut Vec<El>) -> El {
    let catalog = &main.view.catalog;
    let selection = editor.form.model.clone();
    let current = selection
        .as_ref()
        .map(|one| model_id(&one.instance_id, &one.model));
    let kept = selection.clone();
    let mut picker = select(
        editor,
        (List::Model, "task-form-model", "Model"),
        models(main, catalog),
        current,
        move |main, id| {
            if let Some(model) = picked(id, kept.as_ref()) {
                main.choose_task_model(model);
            }
        },
    );
    if let Some(selection) = &selection {
        let words = catalog
            .model(selection)
            .map_or_else(|| selection.model.clone(), |model| model.short.clone());
        picker = picker.current_label(Some(words)).leading(model_sign(
            look,
            main,
            &selection.instance_id,
        ));
    }
    let picker = picker.placeholder("Select a model").build(&look.kit, layer);
    let picker = match &selection {
        Some(selection) => of_account(main, picker, selection),
        None => picker,
    };
    let mut all = row().gap(8.0).child(picker);
    let effort = selection.and_then(|selection| {
        let model = catalog.model(&selection)?;
        let one = (model.traits.iter()).find(|one| one.id.to_lowercase().contains("effort"))?;
        let options = (one.choices.iter().enumerate())
            .filter(|(_, choice)| !choice.typed)
            .map(|(index, choice)| SelectOption::new(index.to_string(), choice.label.clone()))
            .collect();
        let current = chosen(&selection, one)
            .and_then(|set| one.choices.iter().position(|one| one == set))
            .map(|index| index.to_string());
        let (id, choices) = (one.id.clone(), one.choices.clone());
        let effort = select(
            editor,
            (List::Effort, "task-form-effort", "Effort"),
            options,
            current,
            move |main, index| {
                let value = index.parse::<usize>().ok().and_then(|at| choices.get(at));
                if let Some(value) = value {
                    let mut changed = selection.clone();
                    catalog::set(&mut changed, &id, value.value.clone());
                    main.choose_task_model(changed);
                }
            },
        );
        Some(effort.build(&look.kit, layer))
    });
    all = all.children(effort);
    all
}

/// One of a few ways, side by side.
fn choice(
    look: &Look,
    key: &str,
    words: &str,
    on: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    let one = row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(words.to_owned())
        .checked(on)
        .h(28.0)
        .px(10.0)
        .radius(7.0)
        .border(1.0, look.line)
        .items_center()
        .child(text(words.to_owned()).font(SMALL_MEDIUM).color(if on {
            look.text
        } else {
            look.muted
        }))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        });
    if on {
        one.fill(look.hover)
    } else {
        one.hover_fill(look.hover)
    }
}

fn workspace(look: &Look, editor: &Editor) -> El {
    let ways = [
        (Place::Checkout, "task-form-checkout", "Project checkout"),
        (Place::Worktree, "task-form-worktree", "New worktree"),
        (Place::Existing, "task-form-existing", "Specific checkout"),
    ];
    let buttons = row()
        .gap(6.0)
        .flex_wrap()
        .children(ways.map(|(place, key, words)| {
            choice(look, key, words, editor.form.place == place, move |main| {
                main.choose_task_place(place);
            })
        }));
    let all = labelled(look, "Workspace", buttons);
    match editor.form.place {
        Place::Checkout => all,
        Place::Worktree => {
            let placeholder = editor.default_base().unwrap_or("The default branch");
            all.child(labelled(
                look,
                "Base branch",
                input(look, editor, Field::Base, "Base branch", placeholder),
            ))
        }
        Place::Existing => all.child(labelled(
            look,
            "Checkout path",
            input(
                look,
                editor,
                Field::Path,
                "Checkout path",
                "/path/to/checkout",
            ),
        )),
    }
}

fn schedule(look: &Look, main: &Main, editor: &Editor, layer: &mut Vec<El>, now: Millis) -> El {
    let ways = [
        (Mode::Time, "task-form-at-time", "At a time"),
        (Mode::Once, "task-form-once", "Once"),
        (Mode::Interval, "task-form-interval", "Every interval"),
        (Mode::Webhook, "task-form-webhook", "On webhook"),
    ];
    let buttons = row()
        .gap(6.0)
        .flex_wrap()
        .children(ways.map(|(mode, key, words)| {
            choice(look, key, words, editor.form.mode == mode, move |main| {
                main.choose_task_mode(mode);
            })
        }));
    let all = labelled(look, "Schedule", buttons);
    let narrow = |field: El| col().w(160.0).child(field);
    match editor.form.mode {
        Mode::Time => {
            let days = row().gap(4.0).flex_wrap().children(DAY_ORDER.map(|day| {
                let key = format!("task-form-day-{day}");
                choice(look, &key, DAYS[day], editor.form.days[day], move |main| {
                    main.toggle_task_day(day);
                })
            }));
            let zone = main
                .scheduled()
                .and_then(|list| list.zone.as_deref())
                .and_then(|zone| scheduled::zone_label(zone, None, now));
            let time = row()
                .gap(8.0)
                .items_center()
                .child(narrow(input(look, editor, Field::Time, "Run at", "09:00")))
                .children(zone.map(|zone| hint(look, zone)));
            all.child(labelled(look, "Days", days))
                .child(labelled(look, "Run at", time))
        }
        Mode::Once => all.child(labelled(
            look,
            "Run on",
            col()
                .gap(5.0)
                .child(narrow(input(
                    look,
                    editor,
                    Field::RunAt,
                    "Run on",
                    "2026-12-24 09:00",
                )))
                .child(hint(look, "Uses your time zone.")),
        )),
        Mode::Interval => all.child(labelled(
            look,
            "Run every",
            row()
                .gap(8.0)
                .items_center()
                .child(narrow(input(
                    look,
                    editor,
                    Field::Minutes,
                    "Run every",
                    "15",
                )))
                .child(hint(look, "minutes")),
        )),
        Mode::Webhook => all.child(webhook_view::fields(look, main, editor, layer, now)),
    }
}
