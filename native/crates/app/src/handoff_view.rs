//! Moving a thread to a linked machine (`ThreadHandoffDialog`, `ThreadHandoffBanner`) and the
//! settings page of the linked machines (`LinkedEnvironmentsSettings`).

use std::sync::Arc;

use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, MenuItem};
use talia_native_client::handoff::{Handoff, Health, Link, Target};
use talia_native_client::shell::ThreadRow;

use crate::app::handoff::Dialog;
use crate::app::{App, Main};
use crate::composer;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};

type Press = Box<dyn Fn(&mut Main)>;
type Pressed = Box<dyn Fn(&mut App, &mut Tx)>;

fn act(app: &mut App, act: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        act(main);
    }
}

/// The entry of a thread's menu, where the server links to other machines.
pub fn menu_item(main: &Main, server: &Arc<str>, row: &ThreadRow) -> Option<MenuItem> {
    let enabled = main.continue_elsewhere(row)?;
    let (server, id) = (Arc::clone(server), row.id.clone());
    let item = MenuItem::new("Continue on another machine…")
        .aria_disabled(!enabled)
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            app.open_there(&server, tx, |main| main.ask_move(&id));
        });
    Some(item)
}

fn said(words: impl Into<String>, color: Color) -> El {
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

fn machine(look: &Look, dialog: &Dialog, target: &Target) -> El {
    let on = dialog
        .chosen()
        .is_some_and(|one| one.environment_id == target.environment_id);
    let id = target.environment_id.clone();
    choice(
        look,
        format!("handoff-machine:{id}"),
        &target.label,
        target.about().as_deref(),
        on,
        target
            .open()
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
        return button.build(&look.kit).key("handoff-move").disabled(true);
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

/// The question of where the thread goes on.
pub fn dialog(app: &App, main: &Main, dark: bool) -> Option<El> {
    let dialog = main.handoff.dialog.as_ref()?;
    let look = app.look(dark);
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
        Some(Ok(targets)) if targets.is_empty() => col().key("handoff-none").child(said(
            "This machine has no linked machines. Link one with “talia environment link” on \
             the server, or in the web app.",
            look.muted,
        )),
        Some(Ok(targets)) => col()
            .key("handoff-machines")
            .role("radiogroup")
            .label("Machine to continue on")
            .gap(6.0)
            .children(targets.iter().map(|target| machine(look, dialog, target))),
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
                .child(move_button(look, dialog)),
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
            row()
                .key("handoff-banner")
                .role("status")
                .label(words.clone())
                .px(14.0)
                .py(8.0)
                .child(text(words).font(SMALL_MEDIUM).color(look.title).wrap()),
        );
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
    let button = |words: &str, key: String, press: Pressed| {
        Button::new(words)
            .variant(ButtonVariant::Ghost)
            .on_press(move |app: &mut App, tx: &mut Tx| press(app, tx))
            .build(&look.kit)
            .key(key)
    };
    let id = handoff.handoff_id.clone();
    match handoff.state.as_str() {
        "pending" => {
            let (thread, id) = (thread.clone(), id.clone());
            let busy = main.cancelling_move(&id);
            buttons.push(
                button(
                    "Keep it here",
                    format!("handoff-keep:{id}"),
                    Box::new(move |app, _| act(app, |main| main.keep_here(&thread, &id))),
                )
                .disabled(busy),
            );
        }
        "departed" => {
            let there = handoff.thread_id.clone();
            let environment = handoff.environment_id.clone();
            if let Some(there) = there.filter(|_| app.paired_with(&environment)) {
                buttons.push(button(
                    &format!("Open on {machine}"),
                    format!("handoff-open:{id}"),
                    Box::new(move |app, tx| app.open_moved(&environment, &there, tx)),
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
                    Box::new(move |app, _| act(app, |main| main.ask_move(&thread))),
                ));
            }
            let (thread, gone) = (thread.clone(), id.clone());
            buttons.push(button(
                "Dismiss",
                format!("handoff-dismiss:{id}"),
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

fn link(look: &Look, link: &Link, health: &Health) -> El {
    let dot = match health {
        Health::Reachable(None) => look.done,
        Health::Reachable(Some(_)) => look.waiting,
        Health::Expired | Health::Failing(_) => look.failed,
        Health::Unreachable(_) => look.faint,
    };
    let status = health.words();
    let access = link.access_words();
    let urls = link.urls.join(", ");
    col()
        .key(format!("linked:{}", link.environment_id))
        .role("group")
        .label(format!("{} ({access}): {status}", link.label))
        .px(16.0)
        .py(12.0)
        .gap(3.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
                .child(
                    text(link.label.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                ),
        )
        .child(said(format!("{status} · {access}"), look.muted))
        .child(text(urls).font(TINY).color(look.faint).truncate())
}

/// The settings page "Linked machines".
pub fn page(look: &Look, main: &Main, now: i64) -> El {
    let note = |words: &str| text(words.to_owned()).font(SMALL).color(look.muted).wrap();
    match &main.handoff.links {
        None => note("Loading linked machines…").role("status"),
        Some(Err(why)) => text(why.clone())
            .role("alert")
            .font(SMALL)
            .color(look.failed)
            .wrap(),
        Some(Ok(links)) if links.is_empty() => note(
            "No linked machines. Link another machine with “talia environment link” on the \
             server, or in the web app, so that threads can move there.",
        ),
        Some(Ok(links)) => {
            let rows = links
                .iter()
                .map(|one| link(look, one, &one.health(now)))
                .collect();
            crate::settings_page::card(look, rows)
        }
    }
}
