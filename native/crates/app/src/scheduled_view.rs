//! The "Scheduled tasks" page of the settings: the server's tasks, and what can be done with one.

use rune::{El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::connection::State as Connection;
use talia_native_client::schedule_form;
use talia_native_client::scheduled::{self, Run, Schedule, Task};
use talia_native_client::time::Millis;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::app::scheduled::Listed;
use crate::app::{App, Main};
use crate::glance_view;
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::settings_page::{heading, switch};
use crate::sign_in_view::{alert, button, over_window, strong, words};

const ABOUT: &str = "A task runs a prompt on a schedule, in a project checkout or a new worktree, \
                     and shows up in the sidebar as a thread when it runs.";

/// The tasks of the shown machine, or of every machine under its name where there are more.
pub fn page(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>, now: Millis) -> El {
    let machines = app.listed_machines(main);
    // Where a new task goes, as the web app: the shown machine where it takes one, else the first
    // listed that does, with None inside for the shown one; none where no machine takes a task.
    let scope = app.scheduled_scope();
    let shown = app.shown_server();
    let scope = Scope {
        projects: scope.as_deref(),
        shown,
    };
    let other = (machines.iter())
        .find(|one| one.screen.is_some_and(takes_tasks) && scope.has_machine(one.elsewhere));
    let there = match takes_tasks(main) && scope.has_machine(None) {
        true => Some(None),
        false => other.map(|one| one.elsewhere.map(str::to_owned)),
    };
    let content = match main.scheduled() {
        // The chosen project is nowhere any more.
        _ if scope.projects.is_some_and(<[_]>::is_empty) => none_match(look),
        _ if !machines.is_empty() => every_list(look, &machines, scope, there.as_ref(), layer, now),
        Some(list) if list.tasks.is_empty() => nothing(look, there.as_ref()),
        Some(list) if !list.tasks.iter().any(|task| scope.has(None, task)) => none_match(look),
        Some(list) => {
            let zone = list.zone.as_deref();
            let tasks = list.tasks.iter().filter(|task| scope.has(None, task));
            let rows = tasks.enumerate().map(|(index, task)| {
                let one = task_row(look, main, layer, task, zone, now, None);
                if index == 0 {
                    one
                } else {
                    one.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                }
            });
            col()
                .key("task-list")
                .radius(values::CARD)
                .border(1.0, look.line)
                .fill(look.raised)
                .children(rows.collect::<Vec<_>>())
        }
        None => match main.scheduled_lost() {
            Some(reason) => notice(look, "Could not load scheduled tasks", reason),
            None => notice(look, "Loading scheduled tasks…", "").role("status"),
        },
    };
    col()
        .key("scheduled")
        .gap(12.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(heading(
                    look,
                    if machines.is_empty() {
                        &main.environment
                    } else {
                        "Scheduled tasks"
                    },
                ))
                .child(el().grow(1.0))
                .children(
                    (main.scheduled().is_some() || !machines.is_empty()).then(|| {
                        let new = Button::new("New task").variant(Variant::Secondary);
                        starts(look, new, "new-task", there.as_ref(), Main::new_task)
                    }),
                ),
        )
        .children(
            (main.scheduled_problem())
                .filter(|_| machines.is_empty())
                .map(|problem| alert(look, problem)),
        )
        // Over a list from before, which would else pass for the present one.
        .children(
            (main.scheduled().and(main.scheduled_lost()))
                .filter(|_| machines.is_empty())
                .map(|reason| alert(look, &format!("Could not load scheduled tasks: {reason}"))),
        )
        .children(main.linked_task_is_gone().then(|| {
            notice(
                look,
                "Task unavailable",
                "This task was deleted or belongs to a different project.",
            )
            .role("status")
        }))
        .child(content)
}

/// What the page is about: all tasks, or those of one project's copies.
#[derive(Clone, Copy)]
struct Scope<'a> {
    projects: Option<&'a [(String, String)]>,
    shown: &'a str,
}

impl Scope<'_> {
    fn has_machine(self, elsewhere: Option<&str>) -> bool {
        let machine = elsewhere.unwrap_or(self.shown);
        let has = |all: &[(String, String)]| all.iter().any(|(server, _)| server == machine);
        self.projects.is_none_or(has)
    }

    fn has(self, elsewhere: Option<&str>, task: &Task) -> bool {
        let machine = elsewhere.unwrap_or(self.shown);
        let has = |all: &[(String, String)]| {
            let mut all = all.iter();
            all.any(|(server, project)| server == machine && *project == task.project)
        };
        self.projects.is_none_or(has)
    }
}

/// There are tasks, and none of them is of the chosen project.
fn none_match(look: &Look) -> El {
    let about = "No tasks match this environment and project selection.";
    notice(look, "No scheduled tasks", about).key("no-matching-tasks")
}

/// Each machine's tasks under its name and state, and after them a line for the machines that
/// have none to show.
fn every_list(
    look: &Look,
    machines: &[Listed],
    scope: Scope,
    there: Option<&Option<String>>,
    layer: &mut Vec<El>,
    now: Millis,
) -> El {
    let (mut away, mut loading, mut failed, mut none) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut groups = Vec::new();
    // Some machine's tasks are on the page.
    let mut listed = false;
    // Some machine has tasks of other projects.
    let mut hidden = false;
    for machine in machines
        .iter()
        .filter(|one| scope.has_machine(one.elsewhere))
    {
        let label = machine.label.clone();
        let screen = (machine.screen)
            .filter(|screen| matches!(screen.view.connection, Connection::Connected { .. }));
        let Some(screen) = screen else {
            let problem = machine.screen.and_then(Main::scheduled_problem);
            groups.extend(problem.map(|words| alert(look, &format!("{label}: {words}"))));
            away.push(label);
            continue;
        };
        // What was refused of one of its tasks, and why a list from before may be old.
        let said = |words: &str| alert(look, &format!("{label}: {words}"));
        let lost = (screen.scheduled().and(screen.scheduled_lost()))
            .map(|reason| said(&format!("Could not load scheduled tasks: {reason}")));
        let problem = screen.scheduled_problem().map(said);
        let elsewhere = machine.elsewhere;
        let of_scope = |task: &&Task| scope.has(elsewhere, task);
        hidden |= screen
            .scheduled()
            .is_some_and(|list| !list.tasks.iter().all(|task| of_scope(&task)));
        match (screen.scheduled(), screen.scheduled_lost()) {
            (Some(list), _) if list.tasks.iter().any(|task| of_scope(&task)) => {
                let zone = list.zone.as_deref();
                let head = machine_row(look, screen, elsewhere, &label);
                let rows: Vec<El> = (list.tasks.iter())
                    .filter(of_scope)
                    .map(|task| {
                        task_row(look, screen, layer, task, zone, now, elsewhere)
                            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                    })
                    .collect();
                listed = true;
                groups.extend(lost);
                groups.extend(problem);
                groups.push(
                    col()
                        .key(format!("task-list-{}", elsewhere.unwrap_or("here")))
                        .radius(values::CARD)
                        .border(1.0, look.line)
                        .fill(look.raised)
                        .child(head)
                        .children(rows),
                );
            }
            (Some(_), _) => {
                groups.extend(lost);
                groups.extend(problem);
                none.push(label);
            }
            (None, Some(reason)) => failed.push(format!("{label}: {reason}")),
            (None, None) => loading.push(label),
        }
    }
    let instead = match (listed, loading.is_empty()) {
        (false, false) => Some(notice(look, "Loading scheduled tasks…", "").role("status")),
        (false, true) if hidden => Some(none_match(look)),
        (false, true) if !none.is_empty() => Some(nothing(look, there)),
        _ => None,
    };
    let lines = [
        ("Not connected:", away, true),
        ("Loading scheduled tasks on", loading, listed),
        ("Could not load scheduled tasks:", failed, true),
        ("No tasks on", none, listed),
    ];
    let lines = (lines.into_iter())
        .filter(|(_, names, shown)| *shown && !names.is_empty())
        .map(|(said, names, _)| words(look, format!("{said} {}", names.join(", "))).role("status"));
    col()
        .key("task-lists")
        .gap(12.0)
        .children(groups)
        .children(instead)
        .children(lines)
}

/// The head of a machine's tasks: its sign, its name and that it is connected.
fn machine_row(look: &Look, screen: &Main, elsewhere: Option<&str>, label: &str) -> El {
    row()
        .key(format!("task-machine-{}", elsewhere.unwrap_or("here")))
        .role("group")
        .label(format!("{label}, Connected"))
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .child(glance_view::machine(look, screen.server_config().machine()))
        .child(strong(look, label.to_owned()))
        .child(el().grow(1.0))
        .child(text("Connected").font(TINY).color(look.muted))
}

/// A new task can be made on the machine of this screen now.
fn takes_tasks(screen: &Main) -> bool {
    matches!(screen.view.connection, Connection::Connected { .. }) && screen.may_operate()
}

/// A button that opens the dialog of a new task on the machine `there`, filled by `make`; off
/// where there is none.
fn starts(
    look: &Look,
    button: Button,
    key: &str,
    there: Option<&Option<String>>,
    make: impl Fn(&mut Main) + 'static,
) -> El {
    let off = there.is_none();
    let there = there.cloned().flatten();
    button
        .size(Size::Xs)
        .disabled(off)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                make(main);
            }
            if let Some(there) = &there {
                app.move_new_task(there);
            }
        })
        .key(key.to_owned())
}

/// What stands where there is no task: what a task is, examples to start from and how one runs.
/// The examples are for the machine `there`.
fn nothing(look: &Look, there: Option<&Option<String>>) -> El {
    let examples = there.map(|_| {
        let rows = (schedule_form::TEMPLATES.iter()).map(|template| {
            let sign = match template.id {
                "dependency-check" => &icons::PACKAGE,
                "triage-issues" => &icons::INBOX,
                _ => &icons::FLASK,
            };
            let badge = text(template.badge).font(TINY).color(look.muted);
            let start = starts(
                look,
                Button::new("Use template").variant(Variant::Ghost),
                &format!("template-{}", template.id),
                there,
                move |main| main.new_task_from(template),
            );
            // In a narrow window the two go under the words together.
            let then = row().gap(10.0).items_center().child(badge).child(start);
            tile(look, sign, template.title, template.about)
                .flex_wrap()
                .child(then)
        });
        tiles(look, "Start from an example", rows.collect())
    });
    let runs = [
        (
            &icons::ALARM,
            "On schedule",
            "The task starts at its time as long as the environment is running.",
        ),
        (
            &icons::BRANCH,
            "In its workspace",
            "A project checkout or a fresh worktree, with the model you chose.",
        ),
        (
            &icons::MESSAGES,
            "As a thread",
            "It lands in the sidebar as a thread, like any other run.",
        ),
    ];
    let runs = runs.map(|(sign, title, about)| tile(look, sign, title, about));
    col()
        .key("no-tasks")
        .gap(12.0)
        .child(notice(look, "No scheduled tasks yet", ABOUT))
        .children(examples)
        .child(tiles(look, "How a run works", runs.into()))
}

/// A sign, a title and what it says.
fn tile(look: &Look, sign: &'static Icon, title: &str, about: &str) -> El {
    let said = col()
        .grow(1.0)
        .flex_basis(220.0)
        .min_w(0.0)
        .gap(2.0)
        .child(strong(look, title))
        .child(words(look, about));
    row()
        .px(16.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .child(icon(sign, 16.0).color(look.muted))
        .child(said)
}

/// Tiles under a heading, in one frame.
fn tiles(look: &Look, title: &str, rows: Vec<El>) -> El {
    let rows = (rows.into_iter().enumerate()).map(|(index, one)| {
        if index == 0 {
            one
        } else {
            one.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        }
    });
    let frame = col()
        .radius(values::CARD)
        .border(1.0, look.line)
        .fill(look.raised)
        .children(rows.collect::<Vec<_>>());
    col().gap(8.0).child(heading(look, title)).child(frame)
}

/// What stands where there is no list.
fn notice(look: &Look, title: &str, about: &str) -> El {
    col()
        .padding(16.0)
        .gap(4.0)
        .radius(values::CARD)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(strong(look, title))
        .children((!about.is_empty()).then(|| words(look, about)))
}

fn task_row(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    task: &Task,
    zone: Option<&str>,
    now: Millis,
    elsewhere: Option<&str>,
) -> El {
    let busy = main.task_is_busy(&task.id);
    let on = On::of(elsewhere, &task.id);
    let quiet = |words: String| text(words).font(TINY).color(look.muted);
    let mut status = row()
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(quiet(scheduled::schedule_label(task, zone, now)))
        .child(quiet(task.next_label(now)))
        .children(task.run.label().map(|label| badge(look, task.run, label)));
    let thread = task.thread.as_deref().and_then(|id| {
        let title = main.view.shell.thread(id)?.title.clone();
        Some(thread_link(look, &on, id.to_owned(), title))
    });
    status = status.children(thread);
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(text(task.title.clone()).font(TITLE).color(look.text).wrap())
        .child(
            text(task.prompt.clone())
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap()
                .max_lines(2),
        )
        .child(status)
        .children(task.error.clone().map(|error| {
            text(error)
                .font(TINY)
                .color(look.failed)
                .wrap()
                .max_lines(3)
        }));
    row()
        .key(format!("task-{}", on.key))
        .role("group")
        .label(task.title.clone())
        .px(16.0)
        .py(14.0)
        .gap(12.0)
        .items_center()
        .child(about)
        .child(enabled(look, task, &on, busy || !main.may_operate()))
        .child(menu(
            look,
            main,
            layer,
            task,
            &on,
            busy || !main.may_operate(),
        ))
}

/// Which machine a row's task lives on, and the row's part of the keys: two machines can have a
/// task of one id.
#[derive(Clone)]
struct On {
    elsewhere: Option<String>,
    key: String,
}

impl On {
    fn of(elsewhere: Option<&str>, task: &str) -> Self {
        Self {
            elsewhere: elsewhere.map(str::to_owned),
            key: elsewhere.map_or_else(|| task.to_owned(), |there| format!("{task}@{there}")),
        }
    }

    /// Does something on the screen of the task's machine.
    fn there(&self, app: &mut App, act: impl FnOnce(&mut Main)) {
        if let Some(main) = app.task_screen(self.elsewhere.as_deref()) {
            act(main);
        }
    }
}

fn badge(look: &Look, run: Run, label: &str) -> El {
    let color = match run {
        Run::Failed => look.failed,
        Run::Succeeded => look.done,
        _ => look.muted,
    };
    row()
        .h(18.0)
        .px(6.0)
        .radius(values::BADGE)
        .border(1.0, look.line)
        .items_center()
        .child(text(label.to_owned()).font(TINY_MEDIUM).color(color))
}

/// To the one thread the runs of a task go to.
fn thread_link(look: &Look, on: &On, thread: String, title: String) -> El {
    let elsewhere = on.elsewhere.clone();
    row()
        .key(format!("task-thread-{}", on.key))
        .role("button")
        .focusable(true)
        .label(format!("Open thread {title}"))
        .max_w(220.0)
        .radius(5.0)
        .hover_fill(look.hover)
        .child(text(title).font(TINY_MEDIUM).color(look.text).truncate())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_settings();
            }
            let server = elsewhere.clone();
            let server = server.unwrap_or_else(|| app.fronted().to_owned());
            app.open_there(&server, tx, |main| main.open_thread(&thread));
        })
}

fn enabled(look: &Look, task: &Task, at: &On, busy: bool) -> El {
    let id = task.id.clone();
    let on = !task.enabled;
    let control = switch(look, task.enabled)
        .key(format!("task-switch-{}", at.key))
        .label(format!("Enable {}", task.title))
        .disabled(busy);
    if busy {
        return control.opacity(0.5);
    }
    let at = at.clone();
    control.on_press(move |app: &mut App| {
        at.there(app, |main| main.set_task_enabled(&id, on));
    })
}

/// "Edit", "Run now" and "Delete". A webhook's task is run by its webhook alone, and has its
/// "Deliveries" instead.
fn menu(look: &Look, main: &Main, layer: &mut Vec<El>, task: &Task, on: &On, busy: bool) -> El {
    let id = task.id.clone();
    let trigger = IconButton::new(&icons::DOTS, format!("Actions for {}", task.title))
        .size(Square::Sm)
        .icon_size(16.0)
        .disabled(busy)
        .build(look.paint());
    let mut menu = Menu::new(format!("task-menu-{}", on.key))
        .label(format!("Actions for {}", task.title))
        .trigger(trigger)
        .open(!busy && main.task_menu() == Some(task.id.as_str()));
    let (edit, run) = (id.clone(), id.clone());
    let (at_edit, at_run) = (on.clone(), on.clone());
    menu = menu.item(
        MenuItem::new("Edit")
            .key("task-edit")
            .icon(&icons::PENCIL)
            .on_select_tx(move |app: &mut App, _: &mut Tx| {
                at_edit.there(app, |main| main.edit_task(&edit));
            }),
    );
    if task.schedule == Schedule::Webhook {
        let deliveries = id.clone();
        let at = on.clone();
        menu = menu.item(
            MenuItem::new("Deliveries")
                .key("task-deliveries")
                .icon(&icons::INBOX)
                .on_select_tx(move |app: &mut App, _: &mut Tx| {
                    at.there(app, |main| main.open_deliveries(&deliveries));
                }),
        );
    } else {
        menu = menu.item(
            MenuItem::new("Run now")
                .key("task-run")
                .icon(&icons::PLAY)
                .on_select(move |app: &mut App| {
                    at_run.there(app, |main| main.run_task(&run));
                }),
        );
    }
    menu = menu.separator();
    let delete = id.clone();
    let toggle = id.clone();
    let (at_delete, at_toggle, at_close) = (on.clone(), on.clone(), on.clone());
    menu.item(
        MenuItem::new("Delete")
            .key("task-delete")
            .danger(true)
            .on_select(move |app: &mut App| match &at_delete.elsewhere {
                Some(there) => app.ask_delete_there(there, &delete),
                None => at_delete.there(app, |main| main.ask_delete_task(&delete)),
            }),
    )
    .on_toggle(move |app: &mut App| {
        let screen = app.task_screen(at_toggle.elsewhere.as_deref());
        let open = screen.filter(|main| main.may_operate() && !main.task_is_busy(&toggle));
        let Some(open) = open.map(|main| main.task_menu() != Some(toggle.as_str())) else {
            return;
        };
        app.close_task_menus();
        if open {
            at_toggle.there(app, |main| main.toggle_task_menu(&toggle));
        }
    })
    .on_close(move |app: &mut App| at_close.there(app, Main::close_task_menu))
    .build(&look.kit, layer)
}

/// The question before a task is deleted, also one of another machine.
pub fn dialogs(look: &Look, app: &App, main: &Main, window: (f32, f32)) -> Option<El> {
    let there = main.deleting_there().and_then(|(environment, id)| {
        // Not of a machine that is gone meanwhile: nothing could be told to it.
        let screen = app.listed_machines(main).into_iter().find_map(|machine| {
            machine.screen.filter(|screen| {
                machine.elsewhere == Some(environment)
                    && matches!(screen.view.connection, Connection::Connected { .. })
            })
        })?;
        screen.scheduled_task(id)
    });
    let task = main.deleting_task().or(there)?;
    let elsewhere = there.is_some();
    let content = col()
        .gap(14.0)
        .child(
            col()
                .gap(4.0)
                .child(strong(look, format!("Delete \"{}\"?", task.title)))
                .child(words(look, "This cannot be undone.")),
        )
        .child(
            row()
                .gap(8.0)
                .justify_end()
                .child(button(
                    look,
                    "task-delete-no",
                    "Cancel",
                    Variant::Secondary,
                    false,
                    |main| main.answer_delete_task(false),
                ))
                .child(
                    Button::new("Delete")
                        .variant(Variant::DestructiveOutline)
                        .size(Size::Xs)
                        .build(look.paint())
                        .on_press(move |app: &mut App| {
                            if elsewhere {
                                app.delete_there();
                            } else if let Some(main) = app.main_mut() {
                                main.answer_delete_task(true);
                            }
                        })
                        .key("task-delete-yes"),
                ),
        );
    Some(over_window(
        look,
        "delete-task",
        400.0_f32.min(window.0 - 32.0),
        |main| main.answer_delete_task(false),
        content,
    ))
}
