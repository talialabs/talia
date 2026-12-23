//! The workflows of the open thread in its details card (`ThreadLineageWorkflowRow`): each with
//! its phases and agents, whose threads open from here, and its Stop.

use rune::{Color, El, col, el, icon, row, text};
use talia_native_client::time::{Millis, duration};
use talia_native_client::workflows::feed;
use talia_native_client::workflows::tool::{Member, State, Workflow};

use super::WORKFLOW;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY};

/// Nothing for a thread that runs no workflow.
pub(crate) fn section(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let workflows = &main.thread()?.workflows;
    if workflows.is_empty() {
        return None;
    }
    Some(
        col()
            .key("thread-workflows")
            .role("group")
            .label("Workflows of this thread")
            .padding(4.0)
            .gap(2.0)
            .radius(10.0)
            .fill(look.raised)
            .children(
                workflows
                    .iter()
                    .map(|workflow| one(look, main, workflow, now))
                    .collect::<Vec<_>>(),
            ),
    )
}

fn tone(look: &Look, state: State) -> Color {
    match state {
        State::Running | State::Waiting => look.working,
        State::Failed => look.failed,
        _ => look.muted,
    }
}

fn pressed(
    base: El,
    look: &Look,
    key: String,
    label: String,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    base.key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .radius(6.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

fn one(look: &Look, main: &Main, workflow: &Workflow, now: Millis) -> El {
    let id = workflow.id.clone();
    let label = workflow.label().to_owned();
    let open = main.workflow_unfolded(&id);
    let sign = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let fold = {
        let id = id.clone();
        let words = if open { "Collapse" } else { "Expand" };
        pressed(
            el().size(20.0, 20.0)
                .center()
                .child(icon(sign, 12.0).color(look.muted)),
            look,
            format!("thread-workflow-fold-{id}"),
            format!("{words} {label}"),
            move |main| main.toggle_workflow(&id),
        )
    };
    let name = row()
        .h(24.0)
        .px(4.0)
        .gap(6.0)
        .items_center()
        .grow(1.0)
        .min_w(0.0)
        .child(icon(&WORKFLOW, 13.0).color(look.muted))
        .child(
            text(label.clone())
                .font(SMALL)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            text(workflow.state.word())
                .font(TINY)
                .color(tone(look, workflow.state)),
        );
    let name = match workflow.child_thread.clone() {
        // The workflow's own thread.
        Some(child) => pressed(
            name,
            look,
            format!("thread-workflow-{id}"),
            format!("Open {label}"),
            move |main| main.open_thread(&child),
        ),
        None => name.key(format!("thread-workflow-{id}")),
    };
    let stop = workflow.stoppable().then(|| {
        let stopping = main.stopping_workflow().is_some();
        let base = el()
            .size(20.0, 20.0)
            .center()
            .child(icon(&icons::STOP, 12.0).color(if stopping { look.faint } else { look.failed }));
        let id = id.clone();
        pressed(
            base,
            look,
            format!("thread-workflow-stop-{id}"),
            format!("Stop workflow {label}"),
            move |main| main.stop_thread_workflow(&id),
        )
        .help("Stop entire workflow")
    });
    let head = row()
        .gap(2.0)
        .items_center()
        .child(fold)
        .child(name)
        .children(stop);
    let plan = open.then(|| plan(look, main, workflow, now, Place::CONVERSATION));
    col()
        .key(format!("thread-workflow-row-{}", workflow.id))
        .child(head)
        .children(plan)
}

/// Where a workflow's agents are listed.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    /// What its keys begin with: both places can be on the window.
    key: &'static str,
    /// What a press on an agent does with its thread.
    open: fn(&mut Main, &str),
}

impl Place {
    pub(crate) const CONVERSATION: Self = Self {
        key: "thread-workflow",
        open: Main::open_thread,
    };
    /// The panel "Subagents".
    pub(crate) const PANEL: Self = Self {
        key: "panel-workflow",
        open: Main::open_related,
    };
}

/// A workflow's phases and agents.
pub(crate) fn plan(look: &Look, main: &Main, workflow: &Workflow, now: Millis, place: Place) -> El {
    let mut lines = Vec::new();
    for phase in &workflow.phases {
        let running = phase.running();
        let unfolded = main.phase_unfolded(&workflow.id, phase.index, running);
        let word = phase.word();
        let agents = if phase.members.len() == 1 {
            "agent"
        } else {
            "agents"
        };
        let tally = format!("{}/{} {agents}", phase.settled(), phase.members.len());
        let (id, index) = (workflow.id.clone(), phase.index);
        let words = if unfolded { "Collapse" } else { "Expand" };
        let head = row()
            .h(22.0)
            .px(4.0)
            .gap(6.0)
            .items_center()
            .child(
                text(phase.title.clone())
                    .font(TINY)
                    .color(if running { look.text } else { look.muted })
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .children((word == "failed").then(|| text("Failed").font(TINY).color(look.failed)))
            .child(text(tally).font(TINY).color(look.muted));
        lines.push(pressed(
            head,
            look,
            format!("{}-phase-{id}-{index}", place.key),
            format!("{words} {} phase, {word}", phase.title),
            move |main| main.toggle_phase(&id, index, running),
        ));
        if unfolded {
            lines.extend(
                phase
                    .members
                    .iter()
                    .map(|one| member(look, workflow, one, now, place)),
            );
        }
    }
    lines.extend((workflow.unphased.iter()).map(|one| member(look, workflow, one, now, place)));
    if lines.is_empty() {
        lines.push(
            row()
                .px(4.0)
                .child(text("No agents yet").font(TINY).color(look.muted)),
        );
    }
    col().pl(22.0).pb(4.0).gap(1.0).children(lines)
}

fn member(look: &Look, workflow: &Workflow, member: &Member, now: Millis, place: Place) -> El {
    let dot = el().size(6.0, 6.0).radius(3.0).fill(match member.state {
        State::Running | State::Waiting => look.working,
        State::Failed => look.failed,
        State::Completed => look.done,
        _ => look.faint,
    });
    let time = if member.cached {
        Some("Cached".to_owned())
    } else {
        member
            .elapsed(now)
            .map(|elapsed| duration(feed::whole_seconds(elapsed)))
    };
    let line = row()
        .h(22.0)
        .px(4.0)
        .gap(6.0)
        .items_center()
        .child(dot)
        .child(
            text(member.label.clone())
                .font(TINY)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(time.map(|time| text(time).font(TINY).color(look.muted)))
        .help(match &member.detail {
            Some(detail) => format!("{}: {detail}", member.state.word()),
            None => member.state.word().to_owned(),
        });
    let key = format!("{}-agent-{}-{}", place.key, workflow.id, member.index);
    match member.child_thread.clone() {
        Some(child) => pressed(
            line,
            look,
            key,
            format!("Open {} chat", member.label),
            move |main| (place.open)(main, &child),
        ),
        None => line.key(key).label(member.label.clone()),
    }
}
