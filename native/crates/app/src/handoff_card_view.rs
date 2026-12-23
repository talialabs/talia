//! An agent's ask to move its thread, among the thread's rows (`HandoffRequestCard`): the user
//! picks the machine and moves it, or declines.

use rune::{El, col, el, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::handoff::{Asked, Project, Target};
use talia_native_client::thread::Item;

use crate::app::handoff::{Card, named};
use crate::app::second_machine::Then;
use crate::app::{App, Main};
use crate::handoff_view::{NOT_THERE, can_add};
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

/// The projects this app knows of on each machine the card lists, by the machine.
pub type There = Vec<(String, Vec<Project>)>;

pub fn projects_there(app: &App, main: &Main, item: &str) -> There {
    let targets = main.move_card(item).and_then(|card| card.targets.as_ref());
    let targets = targets.and_then(|targets| targets.as_ref().ok());
    let known = targets.into_iter().flatten().filter_map(|target| {
        let there = app.machines.parked(&target.environment_id)?;
        let projects = there.view.shell.projects.iter().map(|one| Project {
            id: one.id.clone(),
            title: one.title.clone(),
            workspace_root: one.workspace_root.clone(),
        });
        Some((target.environment_id.clone(), projects.collect()))
    });
    known.collect()
}

/// The projects to choose from, one row each.
fn choices<'a>(
    look: &Look,
    id: &str,
    chosen: Option<&str>,
    still: bool,
    projects: impl Iterator<Item = &'a Project>,
) -> Vec<El> {
    let rows = projects.map(|project| {
        let (id, picked) = (id.to_owned(), project.id.clone());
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
    });
    rows.collect()
}

/// Which project there the work goes into: named whoever chose it, and open to a change.
/// This shows more than the web app does, since the server takes the agent's choice as it is.
fn project(
    look: &Look,
    id: &str,
    card: Option<&Card>,
    asked: &Asked,
    target: &Target,
    there: &There,
    still: bool,
) -> Option<El> {
    let picked = card.and_then(|card| card.project.as_deref());
    let group = || {
        col()
            .key("move-ask-projects")
            .role("radiogroup")
            .label("Choose a project")
            .gap(6.0)
    };
    let agents = named(asked, target);
    if target.project_selection_required && agents.is_none() {
        let rows = choices(look, id, picked, still, target.choices().iter());
        return Some(
            group()
                .child(said("Choose a project", look.muted))
                .children(rows),
        );
    }
    let current = picked.or(agents).or(target.project_id.as_deref())?;
    let known = there
        .iter()
        .find(|(on, _)| *on == target.environment_id)
        .map(|(_, projects)| projects.as_slice());
    let mut others: Vec<&Project> = target.choices().iter().collect();
    for one in known.unwrap_or_default() {
        if !others.iter().any(|other| other.id == one.id) {
            others.push(one);
        }
    }
    let title = others.iter().find(|one| one.id == current);
    let what = title.map_or_else(
        || format!("the project with the id {current}"),
        |one| format!("the project {} ({})", one.title, one.workspace_root),
    );
    let who = match (picked, agents) {
        (Some(_), _) => "",
        (None, Some(_)) => ", chosen by the agent",
        (None, None) => ", found there by the same repository",
    };
    let words = format!("Into {what}{who}");
    let changing = card.is_some_and(|card| card.changing);
    let other = others.iter().any(|one| one.id != current);
    let change = other.then(|| {
        let key = format!("move-ask-change:{id}");
        let id = id.to_owned();
        row().key("move-ask-change-row").child(
            Button::new("Change project")
                .variant(ButtonVariant::Ghost)
                .disabled(still)
                .on_press(move |app: &mut App| act(app, |main| main.change_card_project(&id)))
                .build(&look.kit)
                .key(key),
        )
    });
    let away = (known.is_none() && !other).then(|| {
        col().key("move-ask-away").child(said(
            format!(
                "To choose another project, connect this app to {}.",
                target.label
            ),
            look.muted,
        ))
    });
    let list = (changing && other && !still)
        .then(|| group().children(choices(look, id, Some(current), still, others.into_iter())));
    Some(
        col()
            .key("move-ask-into")
            .gap(4.0)
            .child(
                col()
                    .key("move-ask-into-words")
                    .role("status")
                    .label(words.clone())
                    .child(said(words, look.text)),
            )
            .children(change)
            .children(away)
            .children(list),
    )
}

/// "Add project and move": the question of the clone, whose move is this card's.
fn add_button(
    main: &Main,
    id: &str,
    asked: &Asked,
    target: Option<&Target>,
    button: Button,
    look: &Look,
) -> El {
    let project = main.thread_row().map(|row| row.project_id.clone());
    let (Some(project), Some(target)) = (project, target) else {
        return button.disabled(true).build(&look.kit).key("move-ask-go");
    };
    let environment = target.environment_id.clone();
    let then = Then::Card {
        item: id.to_owned(),
        thread: asked.thread.clone(),
    };
    let key = format!("move-ask-add:{id}:{environment}");
    button
        .on_press(move |app: &mut App| {
            app.ask_add_project(&project, Some(&environment), Some(then.clone()));
        })
        .build(&look.kit)
        .key(key)
}

/// What is sent there once the thread has arrived.
fn first_message(look: &Look, asked: &Asked) -> El {
    let then = asked.then.as_deref().filter(|then| !then.trim().is_empty());
    let words = match then {
        Some(_) => "The agent's message below is sent there first, and work goes on at once.",
        None => "A short message to continue is sent there, and work goes on at once.",
    };
    col()
        .key("move-ask-then")
        .gap(4.0)
        .child(said(words, look.muted))
        .children(then.map(|then| {
            col()
                .key("move-ask-then-words")
                .role("note")
                .label(then.to_owned())
                .padding(8.0)
                .radius(8.0)
                .border(1.0, look.line)
                .child(said(then.to_owned(), look.text))
        }))
}

pub fn view(
    look: &Look,
    main: &Main,
    item: &Item,
    asked: &Asked,
    there: &There,
    clonable: &[(String, String)],
) -> El {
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
        ))
        .child(first_message(look, asked));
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
        Some(Ok(targets)) if targets.is_empty() => {
            let (id, thread) = (id.clone(), asked.thread.clone());
            col()
                .key("move-ask-none")
                .gap(4.0)
                .child(said("This machine has no linked machines.", look.muted))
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
        Some(Ok(targets)) => col()
            .key("move-ask-machines")
            .role("radiogroup")
            .label("Machine to continue on")
            .gap(6.0)
            .children(targets.iter().map(|one| {
                let on = target.is_some_and(|target| target.environment_id == one.environment_id);
                let (id, environment) = (id.clone(), one.environment_id.clone());
                let adds = can_add(clonable, one) && named(asked, one).is_none();
                let press = ((one.open() || adds) && !still).then(|| {
                    Box::new(move |main: &mut Main| main.pick_card_machine(&id, &environment))
                        as Press
                });
                choice(
                    look,
                    format!("move-ask-machine:{}", one.environment_id),
                    &one.label,
                    if adds {
                        Some(NOT_THERE.into())
                    } else {
                        one.about()
                    }
                    .as_deref(),
                    on,
                    press,
                )
            })),
    });
    body = body
        .children(target.and_then(|target| project(look, &id, card, asked, target, there, still)));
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
    let adds = target.filter(|target| can_add(clonable, target) && named(asked, target).is_none());
    let words = match card {
        Some(card) if card.adding => "Adding the project…",
        _ if busy => "Sent…",
        _ if adds.is_some() => "Add project and move",
        _ => "Move",
    };
    let button = Button::new(words).variant(ButtonVariant::Submit);
    // The key names what the press sends, so that a list that changes under it loses the press.
    let go = match ready.filter(|_| !still) {
        None if adds.is_some() && !still => add_button(main, &id, asked, adds, button, look),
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
