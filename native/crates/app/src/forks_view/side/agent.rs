//! What a subagent's tab has besides its conversation (`SubagentPaneHeader`).

use rune::{El, col, el, row, text};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::Kind;
use talia_native_client::thread::agent::{self, Agent, elapsed};
use talia_native_client::time::Millis;

use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::look::{COLUMN_PAD, Look, SMALL_MEDIUM, TINY};
use crate::{agent_sign, icons, subagent};

/// Its title, how far it is, and what can be done with it as a whole.
pub fn header(app: &App, main: &Main, dark: bool, thread: &str) -> El {
    let look = app.look(dark);
    let row_of = main.view.shell.thread(thread);
    let title = row_of.map_or_else(|| "Subagent".to_owned(), |row| agent::title(&row.title));
    // Its bare sign: the web app's header has no tab (`ThreadRelationshipIcon`).
    let instance = row_of.map(|row| row.provider.as_str());
    let driver = instance.map_or("", |instance| agent_sign::driver(main, instance));
    let sign = agent_sign::of_agent(look, main, instance, driver, 14.0);
    // The row that started it, where that is in the conversation beside: a subagent of a
    // subagent has none here.
    let told = main.thread().and_then(|open| {
        open.items.iter().rev().find_map(|item| match &item.kind {
            Kind::Agent(told) if told.thread.as_deref() == Some(thread) => Some((item, told)),
            _ => None,
        })
    });
    let small = |words: String| {
        text(words)
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
    };
    let (state, took) = told.map_or((None, None), |(item, told)| {
        let live = told.state.is_live();
        // Without a connection nobody knows whether it still runs.
        let now = main.counted_at(app.now);
        let until = if live { Some(now) } else { item.completed };
        let took = item.started.zip(until);
        let took = took.map(|(from, to)| elapsed(to - from));
        (Some(told.state.label().to_owned()), took)
    });
    let stop = stop(look, main, thread, told.map(|(_, told)| &**told));
    let shown = thread.to_owned();
    let open = row_of.is_some().then(|| {
        let name = "Open in main view";
        super::sign(name, &icons::ARROW_UP_RIGHT)
            .help(name)
            .build(look.paint())
            .key("agent-to-main")
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_thread(&shown);
                }
            })
    });
    // In the panel there is a way to the others of its thread.
    let beside = main
        .surface()
        .is_some_and(|surface| matches!(surface, Surface::Side(shown) if shown == thread));
    let back = (beside && main.has_subagents()).then(|| {
        let name = "Back to subagents";
        super::sign(name, &icons::BACK)
            .help(name)
            .build(look.paint())
            .key("agent-back")
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_surface(Surface::Subagents);
                }
            })
    });
    let line = row()
        .key("agent-header")
        .h(36.0)
        .pl(COLUMN_PAD)
        .pr(8.0)
        .gap(8.0)
        .items_center()
        .children(back)
        .child(sign)
        .child(
            text(title)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(super::reconnecting(look, main))
        .children(state.map(small))
        .children(took.map(small))
        .children(stop)
        .children(open);
    col().child(line).child(el().h(1.0).fill(look.line))
}

/// The workflow is stopped whole; one subagent by itself where the server says how. One the
/// server runs in a thread of its own can always have that thread stopped.
fn stop(look: &Look, main: &Main, thread: &str, told: Option<&Agent>) -> Option<El> {
    let button = |name: &'static str| {
        super::sign(name, &icons::STOP)
            .help(name)
            .build(look.paint())
            .key("stop-agent")
    };
    let workflow = main.thread().and_then(|open| {
        let mut all = open.workflows.iter();
        all.find(|one| one.child_thread.as_deref() == Some(thread) && one.stoppable())
    });
    if let Some(workflow) = workflow {
        // One stop is under way at a time.
        if main.stopping_workflow().is_some() {
            return None;
        }
        let id = workflow.id.clone();
        let stops = button("Stop entire workflow").on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.stop_thread_workflow(&id);
            }
        });
        return Some(stops);
    }
    let alone = told.filter(|told| told.state.is_live());
    let alone = alone.and_then(|told| Some((told.id.clone(), told.stop.clone()?)));
    // One of the agent's own program has no thread the server could stop.
    let row = main.view.shell.thread(thread);
    let runs = main.side_running(thread) && row.is_some_and(|row| row.runs_under.is_none());
    if alone.is_none() && !runs {
        return None;
    }
    let thread = thread.to_owned();
    Some(button("Stop subagent").on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            match &alone {
                Some((id, stop)) => main.stop_subagent(&thread, id, stop),
                None => main.stop_side(&thread),
            }
        }
    }))
}

/// What stands under one that takes no messages. The thread it runs under is beside it.
pub fn read_only(look: &Look, main: &Main, row: &ThreadRow, now: Millis) -> El {
    let thread = main.side_chat(&row.id).and_then(|chat| chat.view());
    subagent::bar(look, main, row, thread, now, None, true)
}
