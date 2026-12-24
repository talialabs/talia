//! Moving a thread to a linked machine (`ThreadHandoffDialog`, `ThreadHandoffBanner`).

use std::sync::Arc;

use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, MenuItem};
use talia_native_client::handoff::{Handoff, Target};
use talia_native_client::shell::ThreadRow;

use crate::app::handoff::Dialog;
use crate::app::second_machine::Then;
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::composer;
use crate::look::{Look, SMALL_MEDIUM, TINY, TITLE};

type Press = Box<dyn Fn(&mut Main)>;
type Pressed = Box<dyn Fn(&mut App, &mut Tx)>;

fn act(app: &mut App, act: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        act(main);
    }
}

/// Asks where a thread of any server goes on. The question is that server's, and what is on the
/// window stays.
pub(crate) fn ask(app: &mut App, server: &str, thread: &str) {
    if let Some(main) = app.server_mut(server) {
        main.ask_move(thread);
    }
}

/// The entry of a thread's menu, where the server links to other machines.
pub fn menu_item(main: &Main, server: &Arc<str>, row: &ThreadRow) -> Option<MenuItem> {
    let enabled = main.continue_elsewhere(row)?;
    let (server, id) = (Arc::clone(server), row.id.clone());
    let item = MenuItem::new("Continue on another machine…")
        .aria_disabled(!enabled)
        .on_select(move |app: &mut App| ask(app, &server, &id));
    Some(item)
}

pub(crate) fn said(words: impl Into<String>, color: Color) -> El {
    text(words.into()).font(TINY.lh(16.0)).color(color).wrap()
}

/// One of the things to choose from. Where it cannot be chosen it says why.
fn choice(
    look: &Look,
    key: String,
    name: &str,
    about: Option<&str>,
    on: bool,
    press: Option<Press>,
) -> El {
    let label = match about {
        Some(about) => format!("{name}. {about}"),
        None => name.to_owned(),
    };
    let ink = if press.is_some() {
        look.text
    } else {
        look.faint
    };
    let entry = col()
        .key(key)
        .role("radio")
        .label(label)
        .checked(on)
        .px(12.0)
        .py(8.0)
        .gap(2.0)
        .radius(8.0)
        .border(1.0, if on { look.link } else { look.line })
        .child(
            text(name.to_owned())
                .font(SMALL_MEDIUM)
                .color(ink)
                .truncate(),
        )
        .children(about.map(|about| said(about, look.muted)));
    match press {
        Some(press) => entry
            .focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| act(app, |main| press(main))),
        None => entry.aria_disabled(true),
    }
}

fn machine(look: &Look, dialog: &Dialog, target: &Target, adds: bool) -> El {
    let on = dialog
        .chosen()
        .is_some_and(|one| one.environment_id == target.environment_id);
    let id = target.environment_id.clone();
    let about = if adds {
        Some(NOT_THERE.into())
    } else {
        target.about()
    };
    choice(
        look,
        format!("handoff-machine:{id}"),
        &target.label,
        about.as_deref(),
        on,
        { target.open() || adds }
            .then(|| Box::new(move |main: &mut Main| main.pick_machine(&id)) as Press),
    )
}

/// What the chosen machine still has to be told: which of its projects.
fn projects(look: &Look, dialog: &Dialog) -> Option<El> {
    let target = dialog.chosen()?;
    let choices = target
        .project_choices
        .as_ref()
        .filter(|_| target.project_selection_required)?;
    let rows = choices.iter().map(|project| {
        let id = project.id.clone();
        choice(
            look,
            format!("handoff-project:{}:{id}", target.environment_id),
            &project.title,
            Some(&project.workspace_root),
            dialog.project.as_deref() == Some(id.as_str()),
            Some(Box::new(move |main: &mut Main| {
                main.pick_project_there(&id);
            })),
        )
    });
    Some(
        col()
            .key("handoff-projects")
            .role("radiogroup")
            .label("Choose a project")
            .gap(6.0)
            .child(said("Choose a project", look.muted))
            .children(rows),
    )
}

/// The project the server found there, by its name, where this app knows that machine.
fn found_project(app: &App, look: &Look, dialog: &Dialog) -> Option<El> {
    let target = dialog.chosen()?;
    let id = target
        .project_id
        .as_ref()
        .filter(|_| !target.project_selection_required)?;
    // Its name is known where that machine has been open since the app started.
    let there = app.machines.parked(&target.environment_id);
    let project =
        there.and_then(|there| there.view.shell.projects.iter().find(|one| one.id == *id));
    let words = match project {
        Some(project) => format!("Into the project {}", project.title),
        None if app.paired_with(&target.environment_id) => {
            "Into the project there with the same repository".to_owned()
        }
        None => return None,
    };
    Some(
        col()
            .key("handoff-into")
            .role("status")
            .label(words.clone())
            .child(said(words, look.muted)),
    )
}

fn move_button(look: &Look, dialog: &Dialog) -> El {
    let words = dialog.chosen().map_or_else(
        || "Move thread".to_owned(),
        |target| format!("Move to {}", target.label),
    );
    let button = Button::new(&words).variant(ButtonVariant::Submit);
    // The key names what the press sends, so that a list that changes under it loses the press.
    let Some((target, project)) = dialog.ready() else {
        return button.disabled(true).build(&look.kit).key("handoff-move");
    };
    let thread = dialog.thread.clone();
    let environment = target.environment_id.clone();
    let project = project.map(str::to_owned);
    let key = format!(
        "handoff-move:{thread}:{environment}:{}",
        project.as_deref().unwrap_or_default()
    );
    button
        .on_press(move |app: &mut App| {
            act(app, |main| {
                main.start_move(&thread, &environment, project.as_deref());
            });
        })
        .build(&look.kit)
        .key(key)
}

pub(crate) const NOT_THERE: &str = "The project is not there yet. It can be cloned there.";

/// The machine has no project for the thread, and one can be cloned there.
pub(crate) fn can_add(clonable: &[(String, String)], target: &Target) -> bool {
    target.project_selection_required
        && target.choices().is_empty()
        && clonable.iter().any(|(id, _)| *id == target.environment_id)
}

fn add_button(look: &Look, dialog: &Dialog, project: &str, target: &str) -> El {
    let key = format!("handoff-add:{}:{target}", dialog.thread);
    let then = Then::Move {
        thread: dialog.thread.clone(),
    };
    let (project, target) = (project.to_owned(), target.to_owned());
    Button::new("Add project and move")
        .variant(ButtonVariant::Submit)
        .on_press(move |app: &mut App| {
            app.ask_add_project(&project, Some(&target), Some(then.clone()));
        })
        .build(&look.kit)
        .key(key)
}

/// The question of where a thread goes on, or where a project is added, of whichever server.
pub fn dialog(app: &App, main: &Main, dark: bool) -> Option<El> {
    let asks = |main: &Main| main.handoff.add.is_some() || main.handoff.dialog.is_some();
    let (server, main) = app.screen_with(main, asks)?;
    let drawn = app.drawn_in(&server, || question(app, main, dark))?;
    Some(crate::pane_view::own_machine(&server, drawn))
}

fn question(app: &App, main: &Main, dark: bool) -> Option<El> {
    if let Some(form) = &main.handoff.add {
        return Some(crate::second_machine_view::dialog(app, form, dark));
    }
    let dialog = main.handoff.dialog.as_ref()?;
    let look = app.look(dark);
    let project = main.view.shell.thread(&dialog.thread);
    let project = project
        .map(|row| row.project_id.clone())
        .unwrap_or_default();
    let clonable = crate::app::second_machine::targets(app, main, &project);
    let targets = match &dialog.targets {
        None => col()
            .key("handoff-asking")
            .role("status")
            .label("Asking linked machines…")
            .child(said("Asking linked machines…", look.muted)),
        Some(Err(why)) => col()
            .key("handoff-failed")
            .role("alert")
            .label(why.clone())
            .child(said(why.clone(), look.failed)),
        Some(Ok(targets)) if targets.is_empty() => col()
            .key("handoff-none")
            .gap(8.0)
            .items_start()
            .child(said("This machine has no linked machines.", look.muted))
            .children(main.may_link().then(|| {
                Button::new("Link a machine")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|app: &mut App| {
                        act(app, Main::close_move_question);
                        let server = app.shown_server().to_owned();
                        app.stop_lending();
                        app.open_settings_of(&server, Page::Links);
                    })
                    .build(&look.kit)
                    .key("handoff-link")
            })),
        Some(Ok(targets)) => col()
            .key("handoff-machines")
            .role("radiogroup")
            .label("Machine to continue on")
            .gap(6.0)
            .children(
                targets
                    .iter()
                    .map(|target| machine(look, dialog, target, can_add(&clonable, target))),
            ),
    };
    // Its place is kept, so that nothing below moves when the answer comes.
    let along =
        { Some(&dialog.along) }.filter(|along| !matches!(along, Some(said) if said.is_empty()));
    let along = along.map(|along| {
        let words = along.as_ref().map_or_else(
            || "Reading the branch and changes…".to_owned(),
            |along| along.join(" · "),
        );
        col()
            .key("handoff-along")
            .role("status")
            .label(words.clone())
            .child(said(words, look.text))
    });
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|app: &mut App| act(app, Main::close_move_question))
        .build(&look.kit)
        .key("handoff-cancel");
    let card = col()
        .key("handoff-dialog")
        .role("dialog")
        .label("Continue on another machine")
        .w(460.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| act(app, Main::close_move_question))
        .child(
            col()
                .key("handoff-head")
                .gap(4.0)
                .child(
                    text("Continue on another machine")
                        .font(TITLE)
                        .color(look.text),
                )
                .child(said(dialog.title.clone(), look.text))
                .child(said(
                    "The thread moves with its conversation and its code, including commits you \
                     have not pushed and uncommitted changes. This copy becomes read-only.",
                    look.muted,
                )),
        )
        .children(along)
        .child(targets)
        .children(projects(look, dialog))
        .children(found_project(app, look, dialog))
        .child(
            row()
                .key("handoff-buttons")
                .gap(8.0)
                .child(el().grow(1.0))
                .child(cancel)
                .child(match dialog.chosen() {
                    Some(target) if can_add(&clonable, target) => {
                        add_button(look, dialog, &project, &target.environment_id)
                    }
                    _ => move_button(look, dialog),
                }),
        );
    Some(
        col()
            .key("handoff-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(24.0)
            .pt(96.0)
            .fill(Color::BLACK.alpha(0.2))
            .hit()
            .child(card),
    )
}

/// Over the message field: a move that waits, is under way, is done or failed.
pub fn banner(app: &App, look: &Look, main: &Main) -> Option<El> {
    if let Some(machine) = main.asking_to_move() {
        let words = format!("Asking {machine}…");
        return Some(
            col()
                .key("handoff-banner")
                .role("status")
                .label(words.clone())
                .px(14.0)
                .py(8.0)
                .child(text(words).font(SMALL_MEDIUM).color(look.title).wrap()),
        );
    }
    if let Some(banner) = adopt_banner(look, main) {
        return Some(banner);
    }
    let handoff = main.open_handoff()?;
    let thread = main.thread_id()?.to_owned();
    let machine = handoff.label.clone();
    let (title, mut about) = words(app, handoff);
    if handoff.state == "departing" && main.move_unsure() {
        about = Some(crate::app::handoff::UNSURE.to_owned());
    }
    let failed = handoff.state == "failed";
    let mut buttons = Vec::new();
    let button = |words: &str, key: String, off: bool, press: Pressed| {
        Button::new(words)
            .variant(ButtonVariant::Ghost)
            .disabled(off)
            .on_press(move |app: &mut App, tx: &mut Tx| press(app, tx))
            .build(&look.kit)
            .key(key)
    };
    let id = handoff.handoff_id.clone();
    match handoff.state.as_str() {
        "pending" => {
            let (thread, id) = (thread.clone(), id.clone());
            let busy = main.cancelling_move(&id) || !main.may_move_threads();
            buttons.push(button(
                "Keep it here",
                format!("handoff-keep:{id}"),
                busy,
                Box::new(move |app, _| act(app, |main| main.keep_here(&thread, &id))),
            ));
        }
        "departed" => {
            let there = handoff.thread_id.clone();
            let environment = handoff.environment_id.clone();
            if let Some(there) = there {
                let paired = app.paired_with(&environment);
                let label = machine.clone();
                let here = main.thread_row().map(|row| row.title.clone());
                let press: Pressed = match paired {
                    true => Box::new(move |app, tx| app.open_moved(&environment, &there, tx)),
                    // Not a machine of this app: it is read through this server.
                    false => Box::new(move |app, _| {
                        act(app, |main| {
                            let title = here.as_deref();
                            main.open_linked_thread(&environment, &there, &label, title);
                        });
                    }),
                };
                buttons.push(button(
                    &format!("Open on {machine}"),
                    format!("handoff-open:{id}"),
                    false,
                    press,
                ));
            }
        }
        "failed" => {
            if main
                .thread_row()
                .is_some_and(|row| main.continue_elsewhere(row) == Some(true))
            {
                let thread = thread.clone();
                buttons.push(button(
                    "Try again",
                    format!("handoff-retry:{id}"),
                    false,
                    Box::new(move |app, _| act(app, |main| main.ask_move(&thread))),
                ));
            }
            let (thread, gone) = (thread.clone(), id.clone());
            buttons.push(button(
                "Dismiss",
                format!("handoff-dismiss:{id}"),
                false,
                Box::new(move |app, tx| {
                    act(app, |main| main.dismiss_failed_move(&thread, &gone));
                    if let Some(main) = app.main() {
                        composer::focus(main, tx);
                    }
                }),
            ));
        }
        _ => {}
    }
    let ink = if failed { look.failed } else { look.muted };
    let written = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(title.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .wrap(),
        )
        .children(about.map(|about| said(about, ink)));
    Some(
        row()
            .key("handoff-banner")
            .role("group")
            .label(title)
            .px(14.0)
            .py(8.0)
            .gap(10.0)
            .items_center()
            .child(written)
            .children(buttons),
    )
}

/// A thread that came over a limited link, with the way to take it over.
fn adopt_banner(look: &Look, main: &Main) -> Option<El> {
    let origin = main.adoptable()?;
    let thread = main.thread_id()?.to_owned();
    let title = "This thread was moved here over a limited link";
    let about = format!(
        "Its agent can change only what {origin} started here and cannot use this machine's \
         links, until you make it a normal thread."
    );
    let button = Button::new("Make it a normal thread")
        .variant(ButtonVariant::Ghost)
        .disabled(main.adopting(&thread))
        .on_press({
            let thread = thread.clone();
            move |app: &mut App| act(app, |main| main.adopt(&thread))
        })
        .build(&look.kit)
        .key(format!("handoff-adopt:{thread}"));
    let written = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(title).font(SMALL_MEDIUM).color(look.title).wrap())
        .child(said(about, look.muted));
    Some(
        row()
            .key("handoff-banner")
            .role("group")
            .label(title)
            .px(14.0)
            .py(8.0)
            .gap(10.0)
            .items_center()
            .child(written)
            .child(button),
    )
}

/// What the notice says, and what it says below that.
fn words(app: &App, handoff: &Handoff) -> (String, Option<String>) {
    let machine = &handoff.label;
    match handoff.state.as_str() {
        "pending" => (
            format!("Moving to {machine} when this turn ends"),
            Some("Sending a message keeps it here instead.".to_owned()),
        ),
        "departing" => (format!("Moving to {machine}…"), None),
        "departed" => {
            let mut about = "This copy is read-only.".to_owned();
            if !app.paired_with(&handoff.environment_id) {
                about = format!("{about} Pair this app with {machine} to open it here.");
            }
            (format!("This thread continues on {machine}"), Some(about))
        }
        _ => (
            format!("Could not move to {machine}"),
            handoff.last_error.clone(),
        ),
    }
}
