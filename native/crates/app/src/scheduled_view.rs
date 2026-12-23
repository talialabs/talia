//! The "Scheduled tasks" page of the settings: the server's tasks, and what can be done with one.

use rune::{El, col, el, icon, row, text};
use rune_kit::{ButtonVariant, Menu, MenuItem};
use talia_native_client::scheduled::{self, Run, Schedule, Task};
use talia_native_client::time::Millis;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::settings_page::{heading, switch};
use crate::sign_in_view::{alert, button, over_window, strong, words};

const ABOUT: &str = "A task runs a prompt on a schedule, in a project checkout or a new worktree, \
                     and shows up in the sidebar as a thread when it runs.";

pub fn page(look: &Look, main: &Main, layer: &mut Vec<El>, now: Millis) -> El {
    let content = match main.scheduled() {
        Some(list) if list.tasks.is_empty() => notice(look, "No scheduled tasks yet", ABOUT),
        Some(list) => {
            let zone = list.zone.as_deref();
            let rows = (list.tasks.iter().enumerate()).map(|(index, task)| {
                let one = task_row(look, main, layer, task, zone, now);
                if index == 0 {
                    one
                } else {
                    one.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                }
            });
            col()
                .key("task-list")
                .radius(12.0)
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
                .child(heading(look, &main.environment))
                .child(el().grow(1.0))
                .children(main.scheduled().is_some().then(|| {
                    button(
                        look,
                        "new-task",
                        "New task",
                        ButtonVariant::Neutral,
                        !main.may_operate(),
                        Main::new_task,
                    )
                })),
        )
        .children(main.scheduled_problem().map(|problem| alert(look, problem)))
        // Over a list from before, which would else pass for the present one.
        .children(
            (main.scheduled().and(main.scheduled_lost()))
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

/// What stands where there is no list.
fn notice(look: &Look, title: &str, about: &str) -> El {
    col()
        .padding(16.0)
        .gap(4.0)
        .radius(12.0)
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
) -> El {
    let busy = main.task_is_busy(&task.id);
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
        Some(thread_link(look, &task.id, id.to_owned(), title))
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
        .key(format!("task-{}", task.id))
        .role("group")
        .label(task.title.clone())
        .px(16.0)
        .py(14.0)
        .gap(12.0)
        .items_center()
        .child(about)
        .child(enabled(look, task, busy || !main.may_operate()))
        .child(menu(look, main, layer, task, busy || !main.may_operate()))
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
        .radius(5.0)
        .border(1.0, look.line)
        .items_center()
        .child(text(label.to_owned()).font(TINY_MEDIUM).color(color))
}

/// To the one thread the runs of a task go to.
fn thread_link(look: &Look, task: &str, thread: String, title: String) -> El {
    row()
        .key(format!("task-thread-{task}"))
        .role("button")
        .focusable(true)
        .label(format!("Open thread {title}"))
        .max_w(220.0)
        .radius(5.0)
        .hover_fill(look.hover)
        .child(text(title).font(TINY_MEDIUM).color(look.text).truncate())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_settings();
                main.open_thread(&thread);
            }
        })
}

fn enabled(look: &Look, task: &Task, busy: bool) -> El {
    let id = task.id.clone();
    let on = !task.enabled;
    let control = switch(look, task.enabled)
        .key(format!("task-switch-{}", task.id))
        .label(format!("Enable {}", task.title))
        .disabled(busy);
    if busy {
        return control.opacity(0.5);
    }
    control.on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.set_task_enabled(&id, on);
        }
    })
}

/// "Edit", "Run now" and "Delete". A webhook's task is run by its webhook alone, and has its
/// "Deliveries" instead.
fn menu(look: &Look, main: &Main, layer: &mut Vec<El>, task: &Task, busy: bool) -> El {
    let id = task.id.clone();
    let mut trigger = el()
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .role("button")
        .focusable(true)
        .label(format!("Actions for {}", task.title))
        .disabled(busy)
        .child(icon(&icons::DOTS, 16.0).color(look.muted));
    trigger = if busy {
        trigger.opacity(0.5)
    } else {
        trigger.hover_fill(look.hover)
    };
    let mut menu = Menu::new(format!("task-menu-{id}"))
        .label(format!("Actions for {}", task.title))
        .trigger(trigger)
        .open(!busy && main.task_menu() == Some(task.id.as_str()));
    let (edit, run) = (id.clone(), id.clone());
    menu = menu.item(
        MenuItem::new("Edit")
            .key("task-edit")
            .icon(&icons::PENCIL)
            .on_select(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.edit_task(&edit);
                }
            }),
    );
    if task.schedule == Schedule::Webhook {
        let deliveries = id.clone();
        menu = menu.item(
            MenuItem::new("Deliveries")
                .key("task-deliveries")
                .icon(&icons::INBOX)
                .on_select(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.open_deliveries(&deliveries);
                    }
                }),
        );
    } else {
        menu = menu.item(
            MenuItem::new("Run now")
                .key("task-run")
                .icon(&icons::PLAY)
                .on_select(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.run_task(&run);
                    }
                }),
        );
    }
    menu = menu.separator();
    let delete = id.clone();
    let toggle = id.clone();
    menu.item(
        MenuItem::new("Delete")
            .key("task-delete")
            .danger(true)
            .on_select(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.ask_delete_task(&delete);
                }
            }),
    )
    .on_toggle(move |app: &mut App| {
        if let Some(main) = app.main_mut()
            && main.may_operate()
            && !main.task_is_busy(&toggle)
        {
            main.toggle_task_menu(&toggle);
        }
    })
    .on_close(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.close_task_menu();
        }
    })
    .build(&look.kit, layer)
}

/// The question before a task is deleted.
pub fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let task = main.deleting_task()?;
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
                    ButtonVariant::Neutral,
                    false,
                    |main| main.answer_delete_task(false),
                ))
                .child(button(
                    look,
                    "task-delete-yes",
                    "Delete",
                    ButtonVariant::Danger,
                    false,
                    |main| main.answer_delete_task(true),
                )),
        );
    Some(over_window(
        look,
        "delete-task",
        400.0_f32.min(window.0 - 32.0),
        |main| main.answer_delete_task(false),
        content,
    ))
}
