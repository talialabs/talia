//! The panel "Subagents": every one the thread has started (`ThreadSubagentsPanel`).

use rune::{El, col, el, icon, row, text};
use talia_native_client::shell::ThreadState;
use talia_native_client::thread::agent::{State, elapsed};
use talia_native_client::thread::agent_model;
use talia_native_client::thread::panel::{self, Line, Target};

use crate::app::fold::place;
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::{icons, subagent};

/// The deepest indent there is room for.
const DEPTH: usize = 3;

pub fn panel(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let lines = main.subagent_lines();
    if lines.is_empty() {
        return col()
            .key("subagents-empty")
            .grow(1.0)
            .items_center()
            .justify_center()
            .gap(8.0)
            .child(icon(&icons::AGENT, 20.0).color(look.muted))
            .child(
                text("No subagents yet")
                    .font(SMALL_MEDIUM)
                    .color(look.title),
            );
    }
    let rows = lines.iter().map(|one| line(app, main, look, one));
    let (counts, total) = panel::summary(&lines);
    let small = |words: String| {
        text(words)
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
    };
    let footer = row()
        .key("subagents-summary")
        .h(30.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .child(small(counts).grow(1.0).min_w(0.0).truncate())
        .child(small(total));
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .key("subagents-rows")
                .role("list")
                .label("Subagents")
                .grow(1.0)
                .min_h(0.0)
                .px(6.0)
                .py(6.0)
                .gap(2.0)
                .scroll(crate::issues_view::scrolls())
                .children(rows),
        )
        .child(el().h(1.0).fill(look.line))
        .child(footer)
}

/// One subagent: a press opens its thread.
fn line(app: &App, main: &Main, look: &Look, one: &Line) -> El {
    let child = { one.thread.as_deref() }.and_then(|id| main.view.shell.thread(id));
    let driver = child.map_or("", |child| child.provider.as_str());
    let record = one.record.as_deref().and_then(|id| {
        let mut all = main.thread()?.subagents.iter();
        all.find(|record| record.id == id)
    });
    // What one the server runs in a thread of its own works with is that thread's; else the
    // record's, and the thread's where the record says nothing.
    let chosen = match record {
        Some(record) if record.origin == "app_owned" => child.map(|child| &child.selection),
        _ => record.and_then(|record| record.model_selection.as_ref()),
    };
    let ran = record.and_then(|record| record.model.as_deref());
    let ran = ran.map(str::trim).filter(|model| !model.is_empty());
    let instance = (chosen.map(|selection| selection.instance_id.as_str()))
        .or_else(|| record.and_then(|record| record.provider_instance_id.as_deref()))
        .or_else(|| child.map(|child| child.provider.as_str()));
    let chosen = chosen.or_else(|| {
        let thread = child.filter(|_| ran.is_none());
        thread.map(|child| &child.selection)
    });
    let provider = instance.and_then(|instance| main.catalog().provider(instance));
    let model = agent_model::row_model(provider, ran.unwrap_or_default(), chosen);
    let attention = child.and_then(|child| match child.state {
        ThreadState::NeedsApproval => Some("Needs approval"),
        ThreadState::NeedsInput => Some("Needs input"),
        _ => None,
    });
    let until = one.completed.or_else(|| one.active.then_some(app.now));
    let took = one.started.zip(until);
    let took = took.map(|(from, to)| elapsed(to - from));
    let said = attention.unwrap_or_else(|| one.shown().label());
    let spent = took.clone();
    let state = match took {
        Some(took) => format!("{said} · {took}"),
        None => said.to_owned(),
    };
    let ink = match (attention, one.shown()) {
        (Some(_), _) => look.waiting,
        (None, State::Failed) => look.failed,
        _ => look.muted,
    };
    let small = |words: String| {
        text(words)
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
    };
    let under = (one.children > 0).then(|| {
        row()
            .gap(2.0)
            .items_center()
            .child(icon(&icons::FORK, 10.0).color(look.muted))
            .child(small(one.children.to_string()))
    });
    let first = row()
        .gap(8.0)
        .items_center()
        .child(
            text(one.title.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .children(under)
        .child(el().grow(1.0))
        .child(small(state).color(ink));
    // A branch of its own, not the one the thread above is on.
    let here = main.thread_row().and_then(|row| row.branch.as_deref());
    let branch = child
        .and_then(|child| child.branch.as_deref())
        .filter(|branch| !branch.is_empty() && Some(*branch) != here);
    let branch = branch.map(|branch| {
        row()
            .key(format!("subagent-branch:{}", one.key))
            .gap(2.0)
            .items_center()
            .max_w(112.0)
            .child(icon(&icons::BRANCH, 10.0).color(look.muted))
            .child(
                text(branch.to_owned())
                    .font(TINY.mono())
                    .color(look.muted)
                    .min_w(0.0)
                    .truncate(),
            )
    });
    // The hover card, of a record with an account; else the title and how it is doing.
    let card = record.zip(instance).map(|(record, instance)| {
        let over = Some(record).filter(|_| !one.reran);
        let places = main.thread_row().zip(child).map_or_else(Vec::new, |pair| {
            agent_model::elsewhere(place(pair.0), place(pair.1))
        });
        let model = ran.unwrap_or_default();
        let told = subagent::Told {
            title: one.title.clone(),
            about: agent_model::hover_model(provider, instance, model, chosen),
            places,
            ..subagent::Told::default()
        };
        let preview = over.and_then(|record| {
            let result = record.result.as_deref().unwrap_or_default();
            let progress = record.progress.as_deref().unwrap_or_default();
            agent_model::preview(one.status.is_over(), result, progress)
        });
        let interrupted = over.is_some_and(|record| record.status == "interrupted");
        let state = agent_model::hover_state(one.shown(), interrupted);
        (told, state, preview)
    });
    let preview = one.preview.clone().map(|preview| {
        let ink = match one.shown() {
            State::Failed => look.failed,
            _ => look.muted,
        };
        small(preview).color(ink).grow(1.0).min_w(0.0).truncate()
    });
    let second = (model.is_some() || branch.is_some() || preview.is_some()).then(|| {
        row()
            .gap(8.0)
            .items_center()
            .children(model.map(small))
            .children(branch)
            .children(preview)
    });
    let words = col()
        .key(format!("subagent-open:{}", one.key))
        .role("button")
        .label(one.title.clone())
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .py(6.0)
        .children([Some(first), second].into_iter().flatten());
    let words = match card {
        Some((told, state, preview)) => subagent::hover(words, &told, state, spent, preview),
        None => words.help(one.title.clone()).help_row(said),
    };
    let words = match one.thread.clone() {
        Some(thread) => words.focusable(true).on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_related(&thread);
            }
        }),
        None => words.aria_disabled(true),
    };
    // One stop of a workflow is under way at a time.
    let stoppable = { one.stop.clone() }.filter(|target| {
        !matches!(target, Target::Workflow { .. }) || main.stopping_workflow().is_none()
    });
    let stop = stoppable.map(|target| {
        let (name, help) = match target {
            Target::Workflow { .. } => ("Stop entire workflow".to_owned(), "Stop entire workflow"),
            _ => (format!("Stop subagent {}", one.title), "Stop subagent"),
        };
        let key = format!("subagent-stop:{}", one.key);
        super::side::sign(look, &key, &name, &icons::STOP)
            .help(help)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.stop_line(&target);
                }
            })
    });
    let away = one.thread.clone().map(|thread| {
        let name = "Open in main view";
        let key = format!("subagent-main:{}", one.key);
        super::side::sign(look, &key, name, &icons::ARROW_UP_RIGHT)
            .help(name)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_thread(&thread);
                }
            })
    });
    let depth = f32::from(u8::try_from(one.depth.min(DEPTH)).unwrap_or(0));
    row()
        .key(format!("subagent-line:{}", one.key))
        .role("listitem")
        .pl(8.0 + 16.0 * depth)
        .pr(4.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(subagent::sign(look, driver, 14.0))
        .child(words)
        .children(stop)
        .children(away)
}
