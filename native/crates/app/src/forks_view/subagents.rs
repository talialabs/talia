//! The panel "Subagents": every one the thread has started (`ThreadSubagentsPanel`).

use rune::{Color, El, Tx, col, el, icon, row, text};
use talia_native_client::changes::commits::ago;
use talia_native_client::shell::ThreadState;
use talia_native_client::thread::agent::{State, elapsed, elapsed_compact};
use talia_native_client::thread::agent_model;
use talia_native_client::thread::panel::{self, Line, Plan, Target};
use talia_native_client::workflows::tool::{Member, Phase};

use crate::agent_sign::{self, Account};
use crate::app::fold::place;
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::{icons, subagent};

/// The deepest indent there is room for.
const DEPTH: usize = 3;

pub fn panel(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let lines = app.subagent_lines(main);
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
    let mut rows = Vec::new();
    for one in &lines {
        push(app, main, look, one, one.depth, &mut rows);
    }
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

fn indent(depth: usize) -> f32 {
    8.0 + 16.0 * f32::from(u8::try_from(depth.min(DEPTH)).unwrap_or(0))
}

fn small(look: &Look, words: impl Into<String>) -> El {
    text(words.into())
        .font(TINY)
        .color(look.muted)
        .font_features([(*b"tnum", 1)])
}

/// A row, and what an open workflow has under it.
fn push(app: &App, main: &Main, look: &Look, one: &Line, depth: usize, rows: &mut Vec<El>) {
    let plan = one.plan.as_deref();
    let open = plan.map(|plan| main.workflow_row_open(&one.key, plan.busy));
    rows.push(line(app, main, look, one, depth, open));
    let Some(plan) = plan.filter(|_| open == Some(true)) else {
        return;
    };
    let phases = { plan.workflow.phases.iter() }.filter(|phase| !phase.members.is_empty());
    for phase in phases {
        let running = phase.running();
        let unfolded = main.panel_phase_open(&one.key, phase.index, running);
        rows.push(phase_line(app, look, one, phase, unfolded, depth + 1));
        if unfolded {
            for member in &phase.members {
                push_member(app, main, look, one, plan, member, depth + 1, rows);
            }
        }
    }
    for member in &plan.workflow.unphased {
        push_member(app, main, look, one, plan, member, depth + 1, rows);
    }
}

/// An agent of a workflow, and the subagents it has started.
#[allow(clippy::too_many_arguments)]
fn push_member(
    app: &App,
    main: &Main,
    look: &Look,
    workflow: &Line,
    plan: &Plan,
    member: &Member,
    depth: usize,
    rows: &mut Vec<El>,
) {
    rows.push(member_line(app, main, look, workflow, member, depth));
    let under = { member.child_thread.as_ref() }.and_then(|thread| plan.under.get(thread));
    for one in under.into_iter().flatten() {
        push(app, main, look, one, depth + one.depth, rows);
    }
}

/// The line down the side of what a workflow has.
fn rail(look: &Look) -> El {
    el().w(1.0).h(20.0).fill(look.line)
}

fn phase_line(
    app: &App,
    look: &Look,
    workflow: &Line,
    phase: &Phase,
    unfolded: bool,
    depth: usize,
) -> El {
    let (of, index) = (workflow.key.clone(), phase.index);
    let words = if unfolded { "Collapse" } else { "Expand" };
    let sign = if unfolded {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let tally = format!("{}/{}", phase.settled(), phase.members.len());
    let took = phase.elapsed(app.now).map(elapsed_compact);
    let head = row()
        .key(format!("subagent-phase:{of}:{index}"))
        .role("button")
        .focusable(true)
        .label(format!("{words} {} phase, {}", phase.title, phase.word()))
        .expanded(unfolded)
        .grow(1.0)
        .min_w(0.0)
        .h(24.0)
        .px(4.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_panel_phase_open(&of, index, !unfolded);
            }
        })
        .child(icon(sign, 12.0).color(look.muted))
        .child(
            text(phase.title.clone())
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(small(look, tally))
        .children(took.map(|took| small(look, took)));
    row()
        .key(format!("subagent-phase-line:{}:{index}", workflow.key))
        .role("listitem")
        .pl(indent(depth))
        .pr(4.0)
        .gap(6.0)
        .items_center()
        .child(rail(look))
        .child(head)
}

/// One agent of a workflow: a press opens its thread, where it has one.
fn member_line(
    app: &App,
    main: &Main,
    look: &Look,
    workflow: &Line,
    member: &Member,
    depth: usize,
) -> El {
    let state = member.state.shown();
    let failed = state == State::Failed;
    let ink = if failed { look.failed } else { look.muted };
    let took = member.elapsed(app.now);
    // Its time, where it has started or nothing had to run; else how it is doing.
    let said = if member.cached {
        "Cached".to_owned()
    } else if member.started.is_some() {
        took.map(elapsed_compact).unwrap_or_default()
    } else {
        panel::status_label(state).to_owned()
    };
    let first = row()
        .gap(8.0)
        .items_center()
        .child(
            text(member.label.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .child(el().grow(1.0))
        .child(small(look, said.clone()).color(ink));
    let second = member.card().map(|words| {
        row().child(
            small(look, words)
                .color(ink)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
    });
    let of = workflow.record.as_deref().unwrap_or_default();
    let instance = subagent::workflow_instance(main, of);
    let avatar = avatar(look, main, instance, None, state);
    let key = format!("subagent-member:{}:{}", workflow.key, member.index);
    // The time or "Cached" is not how it is doing, which the name says.
    let name = format!("{}, {}", member.label, panel::status_label(state));
    let words = col()
        .key(format!(
            "subagent-member-open:{}:{}",
            workflow.key, member.index
        ))
        .role("button")
        .label(name)
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .py(6.0)
        .children([Some(first), second].into_iter().flatten());
    let words = match instance {
        Some(instance) => subagent::member_hover(words, main, instance, member, app.now),
        None => words.help(member.label.clone()),
    };
    let words = match member.child_thread.clone() {
        Some(thread) => words
            .focusable(true)
            .on_secondary_press(crate::small_menu_view::side(&thread))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_subagent(&thread);
                }
            }),
        None => words.aria_disabled(true),
    };
    row()
        .key(key)
        .role("listitem")
        .pl(indent(depth))
        .pr(4.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(rail(look))
        .child(avatar)
        .child(words)
}

/// The sign of the account `instance` of the machine `main` with how one of its agents is doing.
/// `driver`: what to go by where that machine does not list the account.
fn avatar(
    look: &Look,
    main: &Main,
    instance: Option<&str>,
    driver: Option<&str>,
    state: State,
) -> El {
    let list = &main.catalog().list;
    let entry = instance.and_then(|instance| list.provider(instance));
    let driver = (entry.map(|one| one.driver.as_str()))
        .or(driver)
        .or(instance)
        .unwrap_or_default();
    let sign = agent_sign::of_agent(look, main, instance, driver, 14.0);
    let account = instance.and_then(|instance| agent_sign::plain(list, instance));
    let tabbed = list.providers().any(|one| one.initials.is_some());
    subagent::avatar(look, sign, account, tabbed, state)
}

/// One subagent: a press opens its thread. `open` is of a workflow's row.
fn line(app: &App, main: &Main, look: &Look, one: &Line, depth: usize, open: Option<bool>) -> El {
    let child = { one.thread.as_deref() }.and_then(|id| main.view.shell.thread(id));
    // A paired machine, where the task's thread is on one.
    let there =
        { one.remote.as_ref() }.and_then(|remote| app.server_screen(&remote.environment_id));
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
    // The row of a task elsewhere names no model: its account is that machine's.
    let model = match one.remote {
        Some(_) => None,
        None => agent_model::row_model(provider, ran.unwrap_or_default(), chosen),
    };
    let attention = child.and_then(|child| match child.state {
        ThreadState::NeedsApproval => Some("Needs approval"),
        ThreadState::NeedsInput => Some("Needs input"),
        _ => None,
    });
    let until = one.completed.or_else(|| one.active.then_some(app.now));
    let took = one.started.zip(until).map(|(from, to)| to - from);
    let shown = one.shown();
    // Its sign and account are those of the machine it is on; of one that this app does not
    // have, only what its record says.
    let avatar = match one.remote {
        Some(_) => {
            let driver = record.map_or("", |record| record.driver.as_str());
            match there {
                Some(there) => avatar(look, there, instance, Some(driver), shown),
                None => {
                    let logo = agent_sign::logo(look, driver, 14.0);
                    subagent::avatar(look, logo, None, false, shown)
                }
            }
        }
        None => avatar(look, main, instance, None, shown),
    };
    let said = attention.unwrap_or_else(|| panel::status_label(shown));
    let spent = took.map(elapsed);
    // Beside a time, the words are only for what the time does not say.
    let labelled = one.active
        || attention.is_some()
        || took.is_none()
        || matches!(shown, State::Failed | State::Waiting);
    let ink: Color = match (attention, shown) {
        (Some(_), _) => look.waiting,
        (None, _) if one.active => look.working,
        (None, State::Failed) => look.failed,
        _ => look.muted,
    };
    let under = (one.children > 0).then(|| {
        row()
            .gap(2.0)
            .items_center()
            .child(icon(&icons::FORK, 10.0).color(look.muted))
            .child(small(look, one.children.to_string()))
    });
    // Its thread is in a tab beside this one.
    let beside = (one.thread.as_deref()).filter(|id| main.subagent_is_beside(id));
    let beside = beside.map(|_| {
        el().size(6.0, 6.0)
            .radius(3.0)
            .fill(look.link)
            .role("img")
            .label("Open beside this thread")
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
        .children(beside)
        .children(under)
        .children((one.remote.as_ref()).map(|remote| small(look, format!("on {}", remote.label))))
        .child(el().grow(1.0))
        .children(labelled.then(|| small(look, said).color(ink)))
        .children(took.map(|took| small(look, elapsed_compact(took))));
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
    let card = record.zip(instance).filter(|_| one.remote.is_none());
    let card = card.map(|(record, instance)| {
        let over = (!one.reran).then_some(record);
        let places = main.thread_row().zip(child).map_or_else(Vec::new, |pair| {
            agent_model::elsewhere(place(pair.0), place(pair.1))
        });
        let model = ran.unwrap_or_default();
        let told = subagent::Told {
            title: one.title.clone(),
            about: agent_model::hover_model(provider, instance, model, chosen),
            account: agent_sign::plain(&main.catalog().list, instance).map(Account::keep),
            places,
            ..subagent::Told::default()
        };
        let preview = over.and_then(|record| {
            let result = record.result.as_deref().unwrap_or_default();
            let progress = record.progress.as_deref().unwrap_or_default();
            agent_model::preview(one.status.is_over(), result, progress)
        });
        let interrupted = over.is_some_and(|record| record.status == "interrupted");
        let state = agent_model::hover_state(shown, interrupted);
        (told, state, preview)
    });
    let preview = one.preview.clone().map(|preview| {
        let ink = match one.shown() {
            State::Failed => look.failed,
            _ => look.muted,
        };
        let words = small(look, preview).color(ink);
        words.grow(1.0).min_w(0.0).truncate()
    });
    // How long ago it changed, of one that is not at work.
    let changed = one.updated.filter(|_| !one.active);
    let changed = changed.map(|then| small(look, ago(then, app.now)));
    let told = model.is_some() || branch.is_some() || preview.is_some() || changed.is_some();
    let second = told.then(|| {
        row()
            .gap(8.0)
            .items_center()
            .children(model.map(|model| small(look, model)))
            .children(branch)
            .children(preview)
            .child(el().grow(1.0))
            .children(changed)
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
    // A thread on a linked machine is gone to, or read through this server.
    let over_there = one.remote.clone();
    let words = match (card, over_there.as_ref()) {
        (Some((told, state, preview)), _) => subagent::hover(words, &told, state, spent, preview),
        (None, Some(remote)) => {
            let how = match there.is_some() {
                true => "Open on",
                false => "Read the thread on",
            };
            let hint = format!("{how} {}", remote.label);
            words.help(one.title.clone()).help_row(hint)
        }
        (None, None) => words.help(one.title.clone()).help_row(said),
    };
    let words = match (one.thread.clone(), over_there) {
        (Some(thread), _) => words
            .focusable(true)
            .on_secondary_press(crate::small_menu_view::side(&thread))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_subagent(&thread);
                }
            }),
        (None, Some(remote)) => {
            let title = one.title.clone();
            words
                .focusable(true)
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    subagent::open_on(app, tx, &remote, &title);
                })
        }
        (None, None) => words.aria_disabled(true),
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
        super::side::sign(&name, &icons::STOP)
            .help(help)
            .build(look.paint())
            .key(key)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.stop_line(&target);
                }
            })
    });
    let away = one.thread.clone().map(|thread| {
        let name = "Open in main view";
        let key = format!("subagent-main:{}", one.key);
        super::side::sign(name, &icons::ARROW_UP_RIGHT)
            .help(name)
            .build(look.paint())
            .key(key)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_thread(&thread);
                }
            })
    });
    let fold = open.map(|open| {
        let words = if open { "Collapse" } else { "Expand" };
        let name = format!("{words} {}", one.title);
        let sign = if open {
            &icons::CHEVRON_UP
        } else {
            &icons::CHEVRON_DOWN
        };
        let key = format!("subagent-fold:{}", one.key);
        let row = one.key.clone();
        super::side::sign(&name, sign)
            .build(look.paint())
            .key(key)
            .expanded(open)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.set_workflow_row_open(&row, !open);
                }
            })
    });
    row()
        .key(format!("subagent-line:{}", one.key))
        .role("listitem")
        .pl(indent(depth))
        .pr(4.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(avatar)
        .child(words)
        .children(stop)
        .children(away)
        .children(fold)
}
