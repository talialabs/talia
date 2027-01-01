//! The dialog of a scheduled task, new or edited, with the fields of the web app's.

use std::borrow::Cow;
use std::sync::Arc;

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{ButtonVariant, Select, SelectOption, TextArea, TextInput};
use talia_native_client::catalog::Catalog;
use talia_native_client::connection::State as Connection;
use talia_native_client::find::lists;
use talia_native_client::schedule_form::{Mode, Place, Runs};
use talia_native_client::scheduled;
use talia_native_client::time::Millis;
use talia_native_client::webhook::{UNENCRYPTED, WITHOUT_CONNECT};
use talia_native_parts::choices::{Chips, Choice, Segmented};
use talia_native_parts::menu::Row;
use talia_native_parts::searched::{Choice as Listed, Fits, Searched};
use talia_native_parts::select;

use crate::app::model_picker::{Offer, Place as ModelPlace};
use crate::app::schedule_form::{Editor, Field, List};
use crate::app::webhook::Hook;
use crate::app::{App, Main};
use crate::floats::searched;
use crate::glance_view;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::model_place_view::controls;
use crate::opened::opened;
use crate::prose::Prose as _;
use crate::settings_page::{outlined, switch};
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
    // Why the machine gives this device no webhook now: it lets it in without Talia Connect for a
    // while, or everybody on the network at home could read the address.
    let without = app.without_connect(app.shown_server());
    let withheld = { without.map(|_| WITHOUT_CONNECT) }
        .or_else(|| main.is_at_the_port_at_home().then_some(UNENCRYPTED));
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
        // Each field has a key: "Delivery" comes and goes between them.
        .child(
            labelled(
                look,
                "Name",
                input(
                    look,
                    editor,
                    Field::Title,
                    "Name",
                    "e.g. Check for Sentry issues",
                ),
            )
            .key("task-form-name-field"),
        )
        .child(
            labelled(
                look,
                "Destination",
                destination(look, app, main, editor, &mut layer),
            )
            .key("task-form-destination-field"),
        )
        .children(
            delivery(look, main, editor, &mut layer)
                .map(|field| field.key("task-form-delivery-field")),
        )
        .child(labelled(look, "Prompt", prompt(look, editor)).key("task-form-prompt-field"))
        .child(
            labelled(
                look,
                "Project",
                project(look, app, main, editor, &mut layer),
            )
            .key("task-form-project-field"),
        )
        .child(
            labelled(
                look,
                "Runs on",
                runs_on(look, app, main, editor, &mut layer),
            )
            .key("task-form-machine-field"),
        )
        .child(workspace(look, editor).key("task-form-workspace-field"))
        .child(
            labelled(look, "Model", model(look, main, editor, &mut layer))
                .key("task-form-model-field"),
        )
        .child(
            schedule(look, main, editor, &mut layer, (now, withheld.is_some()))
                .key("task-form-schedule-field"),
        )
        .children(gate(look, editor).map(|field| field.key("task-form-gate-field")));
    let gone = main.edited_task_is_gone();
    let away = !matches!(main.view.connection, Connection::Connected { .. });
    let withheld = withheld.filter(|_| editor.form.mode == Mode::Webhook);
    let problem = away
        .then_some("Reconnect this environment before saving.")
        .or_else(|| gone.then_some("This scheduled task no longer exists."))
        .or(withheld)
        .or_else(|| editor.error());
    let stopped = away || gone || withheld.is_some() || !main.may_operate();
    let content = col()
        .gap(14.0)
        .child(text(title).role("heading").font(TITLE).color(look.title))
        .child(fields)
        .children(problem.map(|problem| alert(look, problem)))
        .child(footer(look, editor, stopped).key("task-form-foot"));
    let mut all = vec![form_over_window(
        look,
        "task-form",
        560.0_f32.min(window.0 - 32.0),
        Main::dismiss_task_editor,
        content,
    )];
    all.append(&mut layer);
    all.extend(webhook_view::rotate_question(look, editor));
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
            Main::dismiss_task_editor,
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
        .read_only(editor.saving())
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_task();
            }
        })
        .on_edit(move |app: &mut App| app.field(|main| main.task_editor_mut()?.field_mut(field)))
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
        Field::Gate => "task-form-gate",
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
        .read_only(editor.saving())
        .on_edit(|app: &mut App| app.field(|main| main.task_editor_mut()?.field_mut(Field::Prompt)))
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
        Some(app.shown_server().to_owned()),
        |_, _| (),
    )
    .leading(sign)
    .on_choose(|app: &mut App, id, _| {
        if let Some(main) = app.main_mut() {
            main.close_task_list();
        }
        app.move_new_task(id);
    });
    row().child(outlined(look, picker.build(&look.kit, layer)))
}

fn project(look: &Look, app: &App, main: &Main, editor: &Editor, layer: &mut Vec<El>) -> El {
    let scope = app.scheduled_scope();
    let here = app.shown_server();
    let of_scope = |id: &str| {
        let has = |all: &Vec<(String, String)>| all.iter().any(|(s, p)| s == here && p == id);
        scope.as_ref().is_none_or(has)
    };
    // Pinned first. The chosen project stays listed after it is archived.
    let mut projects: Vec<_> = (main.view.shell.projects.iter())
        .filter(|one| one.id == editor.form.project || !one.archived && of_scope(&one.id))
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
    let picker = picker
        .placeholder("Select a project")
        .build(&look.kit, layer);
    row().child(outlined(look, picker))
}

/// The accounts that the form's project has on.
fn offered(main: &Main) -> Cow<'_, Catalog> {
    let project = main.task_editor().map(|editor| &editor.form.project);
    project.map_or_else(
        || Cow::Borrowed(main.catalog()),
        |project| main.offered_in(project),
    )
}

/// The model of a task and its options, which the form keeps until it is saved.
pub(crate) fn task_model() -> ModelPlace {
    ModelPlace {
        options: Some("task-form-effort"),
        unset: "Select a model",
        ..ModelPlace::new(
            "task-form-model",
            "Model",
            |main| Offer {
                catalog: offered(main).into_owned(),
                chosen: main.form_model(),
            },
            Main::choose_task_model,
        )
    }
}

/// The width of the list of threads (`w-80`).
const THREADS: f32 = 320.0;

/// Where the runs go: each to a thread of its own, or all to one.
fn destination(look: &Look, app: &App, main: &Main, editor: &Editor, layer: &mut Vec<El>) -> El {
    let form = &editor.form;
    let modes = (Runs::ALL.iter())
        .map(|one| SelectOption::new(one.wire(), one.label()))
        .collect();
    // Without the modes there is no way back to a new thread each run, so nothing is offered, and
    // the list only shows.
    let mode = form.offers_runs.then(|| {
        let picker = select(
            editor,
            (List::Runs, "task-form-runs", "Destination"),
            modes,
            Some(form.runs.wire().to_owned()),
            |main, id| {
                let runs = Runs::ALL.into_iter().find(|one| one.wire() == id);
                main.choose_task_runs(runs.unwrap_or_default());
            },
        );
        row()
            .key("task-form-mode")
            .child(outlined(look, picker.build(&look.kit, layer)))
    });
    let shell = &main.view.shell;
    let thread = (form.runs != Runs::NewThread).then(|| {
        let title = |title: &str| match title.trim() {
            "" => "Untitled thread".to_owned(),
            title => title.to_owned(),
        };
        let current = form.thread.as_deref().map(|id| {
            let said = shell.thread(id).map(|row| title(&row.title));
            (
                id.to_owned(),
                said.unwrap_or_else(|| format!("Thread {id}")),
            )
        });
        let mut others: Vec<_> = (shell.threads.iter())
            .filter(|row| row.project_id == form.project && row.listed && !row.delegated)
            .filter(|row| row.moved_to.is_none())
            .filter(|row| form.thread.as_deref() != Some(row.id.as_str()))
            .collect();
        others.sort_by_key(|row| std::cmp::Reverse(row.at));
        let others = (others.into_iter()).map(|row| (row.id.clone(), title(&row.title)));
        let all: Vec<(String, String)> = current.into_iter().chain(others).collect();
        let server: Arc<str> = app.shown_server().into();
        // The first is the thread that is chosen.
        let chosen = form.thread.is_some().then(|| all[0].1.as_str());
        let chosen = chosen.unwrap_or("Started by the first run");
        let off = !form.offers_runs || editor.saving();
        let search = &editor.thread_search;
        let button = select::outlined(look.paint(), chosen, search.is_open() && !off, off)
            .w_full()
            .label(format!("Destination thread: {chosen}"));
        let now = form.thread.clone();
        let choices = { all.iter() }
            .map(|(id, title)| {
                let row = Row::choice(title.clone(), now.as_ref() == Some(id)).ticked();
                Listed::new(id.clone(), row)
            })
            .collect();
        let of = Arc::clone(&server);
        let list = Searched::new(
            "task-form-thread",
            "Destination thread",
            choices,
            move |app: &mut App| app.thread_search(&of),
        )
        .hint("Search all threads...")
        .none("No threads found.")
        .fits(Fits {
            words: lists::title,
            typed: lists::in_title,
            apart: false,
        })
        .wide(THREADS)
        .off(off)
        .on_take(move |app, id, _| {
            let main = app
                .server_mut(&server)
                .filter(|_| now.as_deref() != Some(id));
            if let Some(main) = main {
                main.choose_task_thread(id);
            }
        });
        let list = searched(look, list, search, button, layer);
        col().key("task-form-thread-list").child(list)
    });
    let says = match (form.runs, form.thread.is_some()) {
        (Runs::NewThread, _) => "Each run starts a new thread with the workspace and model below.",
        (Runs::Continue, false) => {
            "The first run starts a thread with the workspace and model below. Later runs \
             continue that conversation."
        }
        (Runs::FreshSession, false) => {
            "The first run starts a thread with the workspace and model below. Later runs post \
             there, each in a fresh session without earlier runs' context."
        }
        (Runs::Continue, true) => {
            "Each run continues this conversation, in its workspace and with its current model."
        }
        (Runs::FreshSession, true) => {
            "Each run starts a fresh session in this thread, without earlier runs' context."
        }
    };
    let deletes = (form.runs != Runs::NewThread).then(|| {
        hint(look, "Deleting the thread also deletes this task.").key("task-form-deletes")
    });
    col()
        .key("task-form-destination")
        .gap(6.0)
        .children(mode)
        .children(thread)
        .child(hint(look, says).key("task-form-says"))
        .children(deletes)
}

/// How a prompt reaches a continued thread that is at work.
fn delivery(look: &Look, main: &Main, editor: &Editor, layer: &mut Vec<El>) -> Option<El> {
    let offered =
        editor.form.runs == Runs::Continue && main.task_capability("scheduledTaskSendMode");
    offered.then(|| {
        let steers = editor.form.steers;
        let options = vec![
            SelectOption::new("queue", "Queue"),
            SelectOption::new("auto", "Steer or start"),
        ];
        let picker = select(
            editor,
            (List::Delivery, "task-form-delivery", "Delivery"),
            options,
            Some(if steers { "auto" } else { "queue" }.to_owned()),
            |main, id| main.choose_task_delivery(id == "auto"),
        );
        let says = if steers {
            "Steers the current turn when it can take new input. Otherwise works like Queue, \
             which starts a new turn when the thread is idle."
        } else {
            "Waits for the current turn to finish, then starts a new turn."
        };
        let all = col()
            .gap(6.0)
            .child(row().child(outlined(look, picker.build(&look.kit, layer))))
            .child(hint(look, says));
        labelled(look, "Delivery", all)
    })
}

fn model(look: &Look, main: &Main, editor: &Editor, layer: &mut Vec<El>) -> El {
    // Bound runs follow the thread's own model; the task's is for new threads alone.
    if let Some(bound) = editor.form.thread.as_deref() {
        // One that the app does not list, as an archived one, keeps its model all the same.
        let model = main
            .view
            .shell
            .thread(bound)
            .map(|thread| thread.model.clone());
        let model = model.unwrap_or_else(|| "The thread's own model".to_owned());
        return row()
            .key("task-form-thread-model")
            .child(text(model).font(SMALL).color(look.muted));
    }
    let (catalog, chosen) = (offered(main), main.form_model());
    let buttons = controls(look, main, layer, task_model(), &catalog, chosen.as_ref());
    row().gap(8.0).children(buttons)
}

/// One of a few ways, side by side.
fn choice(key: &str, words: &str, on: bool, press: impl Fn(&mut Main) + 'static) -> Choice {
    Choice::new(key, words, on).on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            press(main);
        }
    })
}

/// The command that decides whether a timed run starts. A webhook's runs are not asked about.
fn gate(look: &Look, editor: &Editor) -> Option<El> {
    let shown = editor.form.offers_gate && editor.form.mode != Mode::Webhook;
    shown.then(|| {
        let example = "test -n \"$(git status --porcelain)\"";
        let field = input(look, editor, Field::Gate, "Gate script", example);
        labelled(look, "Gate script (optional)", field).child(hint(
            look,
            "A shell command that this environment's computer runs without asking before each \
             scheduled run, for at most 60 seconds, in the folder of the task's thread or \
             existing checkout, else of the project. The agent starts only if it ends with exit \
             code 0. \"Run now\" does not run it. Name a script by its full path: agents that \
             work in that folder can change its files, and what a command reads there.",
        ))
    })
}

fn workspace(look: &Look, editor: &Editor) -> El {
    let ways = [
        (Place::Checkout, "task-form-checkout", "Project checkout"),
        (Place::Worktree, "task-form-worktree", "New worktree"),
        (Place::Existing, "task-form-existing", "Specific checkout"),
    ];
    let ways = Segmented::new("task-form-places", "Workspace")
        .fill()
        .choices(ways.map(|(place, key, words)| {
            choice(key, words, editor.form.place == place, move |main| {
                main.choose_task_place(place);
            })
        }));
    let all = labelled(look, "Workspace", ways.build(look.paint()));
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

/// `withheld`: the machine gives this device no webhook now.
fn schedule(
    look: &Look,
    main: &Main,
    editor: &Editor,
    layer: &mut Vec<El>,
    (now, withheld): (Millis, bool),
) -> El {
    let ways = [
        (Mode::Time, "task-form-at-time", "At a time"),
        (Mode::Once, "task-form-once", "Once"),
        (Mode::Interval, "task-form-interval", "Every interval"),
        (Mode::Webhook, "task-form-webhook", "On webhook"),
    ];
    let ways = Segmented::new("task-form-kinds", "Schedule")
        .fill()
        .choices(ways.map(|(mode, key, words)| {
            choice(key, words, editor.form.mode == mode, move |main| {
                main.choose_task_mode(mode);
            })
        }));
    let all = labelled(look, "Schedule", ways.build(look.paint()));
    let narrow = |field: El| col().w(160.0).child(field);
    match editor.form.mode {
        Mode::Time => {
            let days = Chips::new("task-form-days", "Days to run").choices(DAY_ORDER.map(|day| {
                let key = format!("task-form-day-{day}");
                choice(&key, DAYS[day], editor.form.days[day], move |main| {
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
            all.child(labelled(look, "Days", days.build(look.paint())))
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
        Mode::Webhook => all.child(webhook_view::fields(
            look,
            main,
            editor,
            layer,
            (now, withheld),
        )),
    }
}
