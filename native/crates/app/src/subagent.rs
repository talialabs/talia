//! A subagent: its one quiet line under the turn that started it, and, in its own thread, what
//! stands in place of the message field if it takes no messages.

use rune::{El, Tx, col, el, icon, row, text};
use talia_native_client::connection::State as Connection;
use talia_native_client::handoff;
use talia_native_client::shell::{Asking, ThreadRow};
use talia_native_client::thread::agent::{Agent, Outcome, Remote, Report, State, elapsed};
use talia_native_client::thread::agent_model;
use talia_native_client::thread::{Item, ThreadView};
use talia_native_client::time::{Millis, clock};
use talia_native_client::workflows::tool::Member;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::agent_sign::{self, Account, Kept};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, WORK};
use crate::rows::{self, Shown};

/// What a subagent's row says that is not in the row itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    /// Its thread waits for the user.
    pub attention: Option<&'static str>,
    /// Its model and effort, as the model lists word them; empty while unknown.
    pub model: String,
    /// Of the hover text: its thread's title, its model, and where it works if that is not where
    /// the thread above does.
    pub title: String,
    pub about: String,
    pub places: Vec<String>,
    /// Which account its sign stands for, where the logo alone does not say.
    pub account: Option<Kept>,
}

/// The account a workflow's agents work with: that of the record of the workflow.
pub(crate) fn workflow_instance<'a>(main: &'a Main, workflow: &str) -> Option<&'a str> {
    let mut records = main.thread()?.subagents.iter();
    let record = records.find(|record| record.id == workflow)?;
    let chosen = record.model_selection.as_ref();
    (chosen.map(|selection| selection.instance_id.as_str()))
        .or(record.provider_instance_id.as_deref())
}

/// The hover card of an agent of a workflow.
pub(crate) fn member_hover(
    line: El,
    main: &Main,
    instance: &str,
    member: &Member,
    now: Millis,
) -> El {
    let provider = main.catalog().provider(instance);
    let selection = member.selection(instance);
    let model = member.model.as_deref().unwrap_or_default();
    let told = Told {
        title: member.label.clone(),
        about: agent_model::hover_model(provider, instance, model, selection.as_ref()),
        account: agent_sign::plain(&main.catalog().list, instance).map(Account::keep),
        ..Told::default()
    };
    let preview = agent_model::preview(
        member.state.is_over(),
        member.result.as_deref().unwrap_or_default(),
        member.prompt.as_deref().unwrap_or_default(),
    );
    let spent = if member.cached {
        Some("Cached".to_owned())
    } else {
        member.elapsed(now).map(elapsed)
    };
    let state = agent_model::hover_state(member.state.shown(), false);
    hover(line, &told, state, spent, preview)
}

/// The provider's sign, 14 points square, with its account's tab at the lower corner and how it is
/// doing at another (`SubagentAvatar`). `tabbed`: whether any account of that machine has a tab,
/// which lifts the state to the upper corner, so that every row of a list has it in one place.
pub(crate) fn avatar(
    look: &Look,
    sign: El,
    account: Option<Account>,
    tabbed: bool,
    state: State,
) -> El {
    let (left, top) = if tabbed { (14.0, -3.0) } else { (11.0, 11.0) };
    let corner = el().absolute(left, top).child(state_mark(look, state));
    let room = if account.is_some() { 12.0 } else { 0.0 };
    // Beside the sign, not over it.
    let tab = account.map(|account| {
        let tab = agent_sign::tab(look, account, look.window);
        tab.pin(Some(14.5), None, None, Some(-1.0))
    });
    el().size(25.0, 25.0)
        .mr(room)
        .center()
        .child(sign)
        .child(corner)
        .children(tab)
}

fn state_mark(look: &Look, state: State) -> El {
    let mark = match state {
        _ if state.is_live() => look.spinner(12.0, look.muted),
        State::Completed => icon(&icons::CHECK, 12.0).color(look.done),
        State::Failed => icon(&icons::CLOSE, 12.0).color(look.failed),
        _ => el().size(6.0, 6.0).radius(3.0).fill(look.faint),
    };
    el().key("state")
        .size(14.0, 14.0)
        .center()
        .role("img")
        .label(state.label())
        .child(mark)
}

/// The hover card's lines (`SubagentTooltipContent`).
pub(crate) fn hover(
    line: El,
    told: &Told,
    state: &'static str,
    took: Option<String>,
    preview: Option<String>,
) -> El {
    let state = match took {
        Some(took) => format!("{state} · {took}"),
        None => state.to_owned(),
    };
    let account = told.account.as_ref().map(|account| account.name.clone());
    let rows = [Some(told.about.clone()), account, Some(state)]
        .into_iter()
        .flatten()
        .chain(told.places.iter().cloned())
        .chain(preview);
    rows.fold(line.help(told.title.as_str()), El::help_row)
}

pub fn line(item: &Item, agent: &Agent, shown: &Shown) -> El {
    drawn(
        agent,
        agent.detail(),
        (item.started, item.completed),
        None,
        shown,
    )
}

/// The line that says a subagent has ended, with what it came to (`SubagentNotificationLink`).
pub fn reported(item: &Item, report: &Report, shown: &Shown) -> El {
    let at = item.started.or(item.completed);
    let outcome = report.outcome.map(|outcome| (outcome, at));
    let times = (report.started, report.completed);
    drawn(&report.agent, report.detail(), times, outcome, shown)
}

/// `outcome`: how it ended, and when that was said, in place of how it is doing now.
fn drawn(
    agent: &Agent,
    detail: Option<String>,
    (started, completed): (Option<Millis>, Option<Millis>),
    outcome: Option<(Outcome, Option<Millis>)>,
    shown: &Shown,
) -> El {
    let look = shown.look;
    let told = shown.aside.agent.as_ref();
    let attention = told.and_then(|told| told.attention);
    let attention = attention.filter(|_| outcome.is_none());
    let state = outcome.map_or(agent.state.label(), |(outcome, _)| outcome.label);
    let failed = match outcome {
        Some((outcome, _)) => outcome.failed(),
        None => agent.state == State::Failed,
    };
    let detail = detail.filter(|detail| *detail != agent.title && detail != state);
    let (second, ink) = match (attention, detail) {
        (Some(attention), _) => (attention.to_owned(), look.waiting),
        (None, detail) if failed => (detail.unwrap_or_default(), look.failed),
        (None, detail) => (detail.unwrap_or_default(), look.muted),
    };
    let ended = completed.filter(|_| !agent.state.is_live());
    let until = ended.or_else(|| agent.state.is_live().then_some(shown.now));
    let took = started.zip(until);
    let small = |words: String| {
        text(words)
            .font(TINY)
            .color(look.faint)
            .font_features([(*b"tnum", 1)])
    };
    let model = told.map(|told| told.model.clone()).unwrap_or_default();
    let account = told.and_then(|told| told.account.as_ref()).map(Kept::lend);
    let logo = agent_sign::logo(look, &agent.driver, 16.0);
    let sign = agent_sign::beside(look, logo, account, look.window);
    let line = row()
        .key("subagent")
        .h(24.0)
        .gap(6.0)
        .pr(6.0)
        .items_center()
        .radius(6.0)
        // Wider than its column only with an account's tab.
        .child(row().min_w(24.0).center().child(sign))
        .child(
            text(agent.title.as_str())
                .font(WORK)
                .color(look.text.alpha(0.85))
                .min_w(0.0)
                .truncate(),
        )
        .children((agent.remote.as_ref()).map(|remote| small(format!("on {}", remote.label))))
        .child(
            text(second)
                .font(WORK)
                .color(ink)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children((!model.is_empty()).then(|| small(model)));
    let line = match outcome {
        Some((outcome, at)) => {
            let ink = if failed { look.failed } else { look.muted };
            line.child(small(outcome.label.to_owned()).color(ink))
                .children(at.map(|at| small(clock(at, shown.now))))
        }
        None => line
            .children(took.map(|(from, to)| small(elapsed(to - from))))
            .child(state_mark(look, agent.state)),
    };
    let line = match told {
        Some(told) => hover(
            line,
            told,
            agent_model::hover_state(agent.state, agent.interrupted),
            took.map(|(from, to)| elapsed(to - from)),
            agent_model::preview(agent.state.is_over(), &agent.result, &agent.progress),
        ),
        None => line,
    };
    let Some(thread) = agent.thread.clone() else {
        // A task on a linked machine opens there, if this app is paired with it too, and is
        // read through this server else.
        let paired = |id: &str| shown.machines.iter().any(|one| one.environment_id == id);
        return col().child(match agent.remote.clone() {
            Some(remote) => {
                let title = agent.title.clone();
                line.role("button")
                    .focusable(true)
                    .label(format!("Open {}", agent.title))
                    .help_row(open_hint(paired(&remote.environment_id), &remote.label))
                    .hover_fill(look.hover)
                    .on_press(move |app: &mut App, tx: &mut Tx| {
                        rows::hold(app, tx);
                        open_on(app, tx, &remote, &title);
                    })
            }
            None => line,
        });
    };
    // Its tab stands beside the conversation already.
    let line = if shown.beside.is_none() && shown.links.subagent_is_shown(&thread) {
        line.a11y_selected(true)
    } else {
        line
    };
    let other = thread.clone();
    // The list gives a row its room below, which must not squeeze the line's fixed height.
    col().child(
        line.role("button")
            .focusable(true)
            .label(format!("Open {}", agent.title))
            .hover_fill(look.hover)
            .on_secondary_press(crate::small_menu_view::side(&thread))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                rows::hold(app, tx);
                if let Some(main) = app.main_mut() {
                    main.open_subagent(&thread);
                }
            })
            .on_middle_press(move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.open_thread(&other);
                }
            }),
    )
}

/// What a press on a task of a linked machine does (`useLinkedThreadOpener`).
pub(crate) fn open_hint(paired: bool, label: &str) -> String {
    match paired {
        true => format!("Open on {label}"),
        false => format!("Read the thread on {label}"),
    }
}

/// Goes to the thread of a task on a linked machine: on that machine's screen where this app is
/// connected to it, else in a tab that reads it through the shown server
/// (`useLinkedThreadOpener`).
pub(crate) fn open_on(app: &mut App, tx: &mut Tx, remote: &Remote, title: &str) {
    let there = app.server_screen(&remote.environment_id);
    let connected =
        there.is_some_and(|there| matches!(there.view.connection, Connection::Connected { .. }));
    let thread = remote.thread_id.clone();
    if connected {
        app.open_there(&remote.environment_id, tx, |main| main.open_thread(&thread));
        return;
    }
    let paired = there.is_some()
        || (app.machines.known.iter()).any(|one| one.environment_id == remote.environment_id);
    let Some(main) = app.main_mut() else {
        return;
    };
    let (machine, label) = (remote.environment_id.clone(), remote.label.clone());
    let title = title.to_owned();
    if !paired {
        main.open_linked_thread(&machine, &thread, &label, Some(&title));
        return;
    }
    // A machine of this app that is away is read here only while this server links to it.
    main.call(handoff::linked_names(), move |main, answer| {
        let linked = answer
            .is_ok_and(|answer| (handoff::names(&answer).iter()).any(|(one, _)| *one == machine));
        if linked {
            main.open_linked_thread(&machine, &thread, &label, Some(&title));
        } else {
            main.say(None, format!("Could not open: {label} is not connected."));
        }
    });
}

/// "Show 4 more" under the first few subagents of a turn.
pub fn more(look: &Look, key: &str, count: usize, open: bool) -> El {
    let words = if open {
        "Show less".to_owned()
    } else {
        format!("Show {count} more")
    };
    let key = key.to_owned();
    row().pb(8.0).child(
        row()
            .key("more")
            .h(24.0)
            .ml(24.0)
            .px(6.0)
            .gap(4.0)
            .items_center()
            .radius(6.0)
            .role("button")
            .focusable(true)
            .label(words.as_str())
            .expanded(open)
            .hover_fill(look.hover)
            .child(text(words).font(TINY).color(look.muted))
            .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| crate::rows::toggle(app, tx, &key)),
    )
}

/// Over the message field of a thread whose subagent waits for the user: what it asks for, and the
/// way to where it is answered.
pub fn asks(look: &Look, main: &Main, asking: &Asking) -> El {
    let words = if asking.approval {
        "Pending Approval"
    } else {
        "Awaiting Input"
    };
    let thread = asking.thread.clone();
    let open = row()
        .key("answer-there")
        .h(28.0)
        .px(10.0)
        .items_center()
        .radius(8.0)
        .role("button")
        .focusable(true)
        .label(format!("Open {}", asking.title))
        .hover_fill(look.hover)
        .child(text("Open").font(SMALL_MEDIUM).color(look.text))
        .on_secondary_press(crate::small_menu_view::side(&thread))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_subagent(&thread);
            }
        });
    col().items_center().px(main.lane_pad()).pb(6.0).child(
        row()
            .key("subagent-asks")
            .role("status")
            .w_full()
            .max_w(look.column)
            .h(40.0)
            .px(12.0)
            .gap(8.0)
            .items_center()
            .radius(values::CARD)
            .border(1.0, look.line)
            .child(text(words).font(SMALL_MEDIUM).color(look.waiting))
            .child(
                text(asking.title.as_str())
                    .font(SMALL)
                    .color(look.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .child(open),
    )
}

/// In place of the message field of a subagent that its provider's program runs: it takes no
/// messages (`ProviderSubagentBar`). It says how `thread` does, once that is loaded. `compact`:
/// there is room only for the sign of "Subagent work", and none for "Runs on its own".
pub(crate) fn bar(
    look: &Look,
    main: &Main,
    row_of: &ThreadRow,
    thread: Option<&ThreadView>,
    now: Millis,
    parent: Option<&str>,
    compact: bool,
) -> El {
    let selection = &row_of.selection;
    let listed = main.catalog().model(selection);
    let model = listed.map_or(row_of.model.as_str(), |model| model.short.as_str());
    let sign = agent_sign::in_line(look, main, &row_of.provider, 16.0, look.window);
    let effort = { main.catalog().provider(&selection.instance_id) }.and_then(|provider| {
        let slug = agent_model::resolve(provider, &selection.model)
            .map_or(selection.model.as_str(), |model| model.slug.as_str());
        agent_model::effort(provider, selection, slug)
    });
    let status = { thread }
        .and_then(|thread| thread.alone.as_ref())
        .map_or_else(|| "Starting".to_owned(), |alone| alone.words(now));
    let driver = main.catalog().provider(&selection.instance_id);
    let driver = driver.map_or(row_of.provider.as_str(), |it| it.driver.as_str());
    let work = (driver == "antigravity").then(|| work_button(look, &row_of.id, compact));
    // In a message area under 320 points only its arrow stands there, as in the web app.
    let tight = main.lane_is_tight();
    let open = parent
        .map(str::to_owned)
        .map(|parent| open_parent(look, parent, tight));
    let name = text(model)
        .font(SMALL_MEDIUM)
        .color(look.text)
        .min_w(0.0)
        .truncate();
    let effort = effort.map(|effort| text(effort).font(SMALL).color(look.muted));
    let status = text(status)
        .font(SMALL)
        .color(look.muted)
        .font_features([(*b"tnum", 1)])
        .min_w(0.0)
        .truncate();
    // With little room the status has a line of its own under the model, as in the web app.
    let said: Vec<El> = if compact {
        let lead = row().gap(8.0).items_center().min_w(0.0);
        let lead = lead.child(name).children(effort);
        let lines = col().key("said").grow(1.0).min_w(0.0);
        vec![lines.child(lead).child(status)]
    } else {
        let lead = [Some(name), effort, Some(status.grow(1.0))];
        lead.into_iter().flatten().collect()
    };
    let foot = col().key("subagent-foot").items_center();
    foot.px(main.lane_pad()).pb(12.0).child(
        row()
            .key("subagent-bar")
            .role("group")
            .label("Subagent")
            .w_full()
            .max_w(look.column)
            .h(44.0)
            .px(12.0)
            .gap(8.0)
            .items_center()
            .radius(values::CARD)
            .border(1.0, look.line)
            .child(sign)
            .children(said)
            // Without the room for it, it goes, as in the web app.
            .children((!compact).then(|| text("Runs on its own").font(SMALL).color(look.muted)))
            .children(work)
            .children(open),
    )
}

/// Goes to the thread this one runs under: its words, or its arrow alone where there is no room.
fn open_parent(look: &Look, parent: String, tight: bool) -> El {
    let label = "Open parent";
    let button = if tight {
        IconButton::new(&icons::ARROW_UP_LEFT, label)
            .size(Square::Xs)
            .icon_size(14.0)
            .help(label)
            .build(look.paint())
    } else {
        row()
            .h(28.0)
            .px(10.0)
            .items_center()
            .radius(8.0)
            .role("button")
            .focusable(true)
            .label(label)
            .hover_fill(look.hover)
            .child(text(label).font(SMALL_MEDIUM).color(look.text))
    };
    button.key("open-parent").on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.open_thread(&parent);
        }
    })
}

/// Opens what the helpers of this subagent did (`NativeChildWorkDialog`).
fn work_button(look: &Look, thread: &str, compact: bool) -> El {
    let label = "Subagent work";
    let button = match compact {
        true => IconButton::new(&icons::LIST_TREE, label)
            .size(Square::Xs)
            .icon_size(14.0)
            .help(label)
            .build(look.paint()),
        false => Button::new(label)
            .variant(Variant::GhostMuted)
            .size(Size::Xs)
            .icon(&icons::LIST_TREE)
            .build(look.paint()),
    };
    let thread = thread.to_owned();
    button.key("subagent-work").on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.open_native_work(&thread);
        }
    })
}
