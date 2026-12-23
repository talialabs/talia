//! An agent's ask to move its thread, among the thread's rows (`HandoffRequestCard`): the user
//! picks the machine and moves it, or declines.

use rune::{El, col, el, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::handoff::Asked;
use talia_native_client::thread::Item;

use crate::app::{App, Main};
use crate::handoff_view::{Press, choice, said};
use crate::look::{Look, SMALL_MEDIUM, TITLE};

const TITLE_WORDS: &str = "Move this thread";

fn act(app: &mut App, act: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        act(main);
    }
}

/// An answered ask, or one of the thread this one was forked from: one line.
fn line(look: &Look, id: &str, words: &str) -> El {
    row()
        .key(format!("move-ask:{id}"))
        .role("status")
        .label(format!("{TITLE_WORDS}: {words}"))
        .py(6.0)
        .gap(8.0)
        .child(text(TITLE_WORDS).font(SMALL_MEDIUM).color(look.text))
        .child(said(words, look.muted))
}

pub fn view(look: &Look, main: &Main, item: &Item, asked: &Asked) -> El {
    let id = item.id.clone();
    if asked.status != "pending" {
        return line(look, &id, &asked.answered());
    }
    if main.thread_id() != Some(asked.thread.as_str()) {
        return line(look, &id, "Waiting in the original thread");
    }
    let card = main.move_card(&id);
    let may = main.may_answer_move();
    let busy = card.is_some_and(|card| card.busy);
    let still = !may || busy;
    let mut body = col()
        .key(format!("move-ask:{id}"))
        .role("group")
        .label("Move this thread to another machine?")
        .padding(14.0)
        .gap(8.0)
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .on_mount({
            let (id, thread) = (id.clone(), asked.thread.clone());
            move |app: &mut App, _| act(app, |main| main.move_card_shown(&id, &thread))
        })
        .child(
            text("Move this thread to another machine?")
                .font(TITLE)
                .color(look.title)
                .wrap(),
        )
        .child(said(
            "It moves with its conversation and its code, uncommitted changes included. This \
             copy becomes read-only.",
            look.muted,
        ));
    let target = card.and_then(|card| card.target(asked));
    body = body.child(match card.and_then(|card| card.targets.as_ref()) {
        None => col()
            .key("move-ask-asking")
            .child(said("Asking linked machines…", look.muted)),
        Some(Err(why)) => {
            let (id, thread) = (id.clone(), asked.thread.clone());
            col()
                .key("move-ask-failed")
                .role("alert")
                .label(why.clone())
                .gap(4.0)
                .child(said(why.clone(), look.failed))
                .child(
                    row().child(
                        Button::new("Ask again")
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |app: &mut App| {
                                act(app, |main| main.ask_card_machines(&id, &thread));
                            })
                            .build(&look.kit)
                            .key("move-ask-again"),
                    ),
                )
        }
        Some(Ok(targets)) if targets.is_empty() => col()
            .key("move-ask-none")
            .child(said("This machine has no linked machines.", look.muted)),
        Some(Ok(targets)) => col()
            .key("move-ask-machines")
            .role("radiogroup")
            .label("Machine to continue on")
            .gap(6.0)
            .children(targets.iter().map(|one| {
                let on = target.is_some_and(|target| target.environment_id == one.environment_id);
                let (id, environment) = (id.clone(), one.environment_id.clone());
                let press = (one.open() && !still).then(|| {
                    Box::new(move |main: &mut Main| main.pick_card_machine(&id, &environment))
                        as Press
                });
                choice(
                    look,
                    format!("move-ask-machine:{}", one.environment_id),
                    &one.label,
                    one.about().as_deref(),
                    on,
                    press,
                )
            })),
    });
    let projects = target
        .filter(|target| target.project_selection_required)
        .filter(|target| {
            asked.environment_id.as_ref() != Some(&target.environment_id)
                || asked.project_id.is_none()
        });
    body = body.children(projects.map(|target| {
        let chosen = card.and_then(|card| card.project.as_deref());
        col()
            .key("move-ask-projects")
            .role("radiogroup")
            .label("Choose a project")
            .gap(6.0)
            .child(said("Choose a project", look.muted))
            .children(target.choices().iter().map(|project| {
                let (id, picked) = (id.clone(), project.id.clone());
                let press = (!still).then(|| {
                    Box::new(move |main: &mut Main| main.pick_card_project(&id, &picked)) as Press
                });
                choice(
                    look,
                    format!("move-ask-project:{}", project.id),
                    &project.title,
                    Some(&project.workspace_root),
                    chosen == Some(project.id.as_str()),
                    press,
                )
            }))
    }));
    let why = card.and_then(|card| card.error.clone());
    body = body.children(match why {
        Some(why) => Some(
            col()
                .key("move-ask-error")
                .role("alert")
                .label(why.clone())
                .child(said(why, look.failed)),
        ),
        None => (!may).then(|| {
            col().key("move-ask-may").child(said(
                "Only someone who can run agents on this machine can move it or decline.",
                look.muted,
            ))
        }),
    });
    let ready = card.and_then(|card| card.ready(asked));
    let words = if busy { "Sent…" } else { "Move" };
    let button = Button::new(words).variant(ButtonVariant::Submit);
    // The key names what the press sends, so that a list that changes under it loses the press.
    let go = match ready.filter(|_| !still) {
        None => button.disabled(true).build(&look.kit).key("move-ask-go"),
        Some((target, project)) => {
            let environment = target.environment_id.clone();
            let project = project.map(str::to_owned);
            let key = format!(
                "move-ask-go:{id}:{environment}:{}",
                project.as_deref().unwrap_or_default()
            );
            let (id, asked) = (id.clone(), asked.clone());
            button
                .on_press(move |app: &mut App| {
                    act(app, |main| {
                        main.move_asked(&id, &asked, &environment, project.as_deref());
                    });
                })
                .build(&look.kit)
                .key(key)
        }
    };
    let decline = {
        let key = format!("move-ask-decline:{id}");
        let (id, thread) = (id.clone(), asked.thread.clone());
        Button::new("Not now")
            .variant(ButtonVariant::Ghost)
            .disabled(still)
            .on_press(move |app: &mut App| act(app, |main| main.decline_move(&id, &thread)))
            .build(&look.kit)
            .key(key)
    };
    let buttons = row()
        .key("move-ask-buttons")
        .gap(8.0)
        .child(el().grow(1.0))
        .child(decline)
        .child(go);
    col().py(8.0).child(body.child(buttons))
}
