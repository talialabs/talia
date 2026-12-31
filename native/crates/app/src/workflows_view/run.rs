//! One run (`WorkflowRunFeed`): its header, the questions it has open, its steps one line each,
//! and beside them what the step in view came to.

use std::sync::Arc;

use rune::{Color, El, Tx, col, el, icon, row, text};
use talia_native_client::shell::ThreadState;
use talia_native_client::time::{Millis, duration};
use talia_native_client::workflows::feed::{self, Beat};
use talia_native_client::workflows::list::{self, Node};
use talia_native_client::workflows::{
    Question, Run, Snapshot, Status, Step, StepKind, StepStatus, ThreadPlace,
};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use super::{ago, asks, chip, prose, small_button, tone};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::{agent_sign, icons};

/// An agent that wrote a page gets a few lines of it.
const SAID_SHOWN: usize = 320;
const TIMELINE: f32 = 320.0;
/// The least a step's name keeps beside its state and time.
const NAMED: f32 = 96.0;

pub(crate) fn status_word(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Running => "running",
        StepStatus::Completed => "completed",
        StepStatus::Failed => "failed",
    }
}

/// The web links a question offers.
pub(crate) fn links(look: &Look, links: &[(String, String)]) -> Option<El> {
    (!links.is_empty()).then(|| {
        row().gap(8.0).flex_wrap().children(
            links
                .iter()
                .map(|(label, url)| {
                    let url = url.clone();
                    row()
                        .key(format!("workflow-link-{url}"))
                        .role("link")
                        .focusable(true)
                        .label(label.clone())
                        .h(24.0)
                        .px(8.0)
                        .radius(6.0)
                        .border(1.0, look.line)
                        .items_center()
                        .hover_fill(look.hover)
                        .child(text(label.clone()).font(TINY_MEDIUM).color(look.text))
                        .on_press(move |app: &mut App, tx: &mut Tx| {
                            if tx.open_url(&url).is_err()
                                && let Some(main) = app.main_mut()
                            {
                                main.notice =
                                    Some(format!("This link cannot be opened here: {url}"));
                            }
                        })
                })
                .collect::<Vec<_>>(),
        )
    })
}

/// The step a row stands for, as a person picks it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Working,
    Input,
    Quiet,
    Done,
    Failed,
    Ended,
}

fn mark(look: &Look, state: Mark) -> El {
    let (ring, dot) = match state {
        Mark::Working => (look.working, Some(look.working)),
        Mark::Input => (look.waiting, Some(look.waiting)),
        Mark::Quiet => (look.muted, Some(look.muted)),
        Mark::Done | Mark::Ended => (look.faint, None),
        Mark::Failed => (look.failed, None),
    };
    let inside = match state {
        Mark::Done => Some(text("✓").font(TINY).color(look.muted)),
        Mark::Failed => Some(text("!").font(TINY_MEDIUM).color(look.failed)),
        Mark::Ended => Some(el().size(6.0, 1.5).fill(look.muted)),
        _ => dot.map(|dot| el().size(6.0, 6.0).radius(3.0).fill(dot)),
    };
    el().size(17.0, 17.0)
        .radius(9.0)
        .border(1.5, ring)
        .center()
        .children(inside)
}

/// One line of the run: its mark, name, a word on how it went, what it is doing, its time.
struct Line {
    key: String,
    mark: Mark,
    /// The logo before an agent's name.
    lead: Option<El>,
    name: String,
    note: Option<String>,
    note_color: Color,
    verb: Option<(String, Color)>,
    time: Option<String>,
    /// A step of those that ran at once, a little to the right.
    sub: bool,
}

fn line(look: &Look, line: Line, picked: bool, current: bool) -> El {
    let key = line.key.clone();
    // What is seen in the row, said too: how it stands, and its time.
    let verb = line.verb.as_ref().map(|(verb, _)| verb.as_str());
    let label = [Some(line.name.as_str()), line.note.as_deref(), verb]
        .into_iter()
        .chain([line.time.as_deref()])
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    // Alone it may take all of the room.
    let most = if line.note.is_some() { 200.0 } else { TIMELINE };
    let said = row()
        .grow(1.0)
        .flex_basis(NAMED)
        .shrink()
        .min_w(0.0)
        .gap(8.0)
        .items_center()
        .child(
            text(line.name)
                .font(if current || picked {
                    SMALL_MEDIUM
                } else {
                    SMALL
                })
                .color(look.text)
                .truncate()
                .max_w(most),
        )
        .children(line.note.map(|note| {
            text(note)
                .font(TINY)
                .color(line.note_color)
                .truncate()
                // What came of the step gives way first, and only then its name.
                .shrink_by(1_000.0)
        }));
    // Without room for the name beside them they go under it, and at last under each other.
    let stands = row()
        .shrink()
        .min_w(0.0)
        .max_w_full()
        .flex_wrap()
        .gap(8.0)
        .items_center()
        .children(
            line.verb
                .map(|(verb, color)| text(verb).font(TINY).color(color).truncate()),
        )
        // At least this wide, so that short times stand under each other.
        .child(
            row().min_w(52.0).justify_end().children(
                line.time
                    .map(|time| text(time).font(TINY).color(look.muted)),
            ),
        );
    let base = row()
        .key(format!("workflow-{}", line.key))
        .role("button")
        .focusable(true)
        .checked(picked)
        .label(label)
        .min_h(30.0)
        .py(4.0)
        .pl(if line.sub { 26.0 } else { 4.0 })
        .pr(8.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .child(mark(look, line.mark))
        .children(line.lead)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .flex_wrap()
                .gap(8.0)
                .items_center()
                .child(said)
                .child(stands),
        )
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_workflow_step(&key);
            }
        });
    if picked {
        base.fill(look.card)
    } else {
        base.hover_fill(look.hover)
    }
}

/// What an agent's thread is doing, when it needs a person or has not started.
fn agent_state(main: &Main, thread: Option<&ThreadPlace>) -> Option<ThreadState> {
    let thread = thread.filter(|place| place.environment.is_none())?;
    main.view.shell.thread(&thread.thread).map(|row| row.state)
}

fn model(main: &Main, thread: Option<&ThreadPlace>) -> Option<String> {
    let thread = thread.filter(|place| place.environment.is_none())?;
    let row = main.view.shell.thread(&thread.thread)?;
    Some(row.model.clone())
}

/// The logo of the account that runs a step's agent, where its thread is here to say.
fn agent_logo(look: &Look, main: &Main, thread: Option<&ThreadPlace>) -> Option<El> {
    let thread = thread.filter(|place| place.environment.is_none())?;
    let row = main.view.shell.thread(&thread.thread)?;
    let instance = row.selection.instance_id.as_str();
    main.catalog().list.provider(instance)?;
    let driver = agent_sign::driver(main, instance);
    Some(agent_sign::of_agent(
        look,
        main,
        Some(instance),
        driver,
        14.0,
    ))
}

fn queued(beat: &Beat) -> String {
    match beat.ahead {
        None | Some(0) => "queued, next in line".to_owned(),
        Some(ahead) => format!("queued, {ahead} ahead"),
    }
}

fn wakes(beat: &Beat, now: Millis) -> String {
    let wakes = beat
        .detail
        .as_deref()
        .and_then(talia_native_client::time::millis);
    match wakes.filter(|wakes| *wakes > now) {
        Some(wakes) => format!("wakes in {}", duration(feed::whole_seconds(wakes - now))),
        None => "about to wake".to_owned(),
    }
}

fn beat_line(
    look: &Look,
    main: &Main,
    beat: &Beat,
    child: Option<&Node>,
    asks: bool,
    now: Millis,
    sub: bool,
) -> Line {
    let under = beat.status == StepStatus::Running;
    let failed = beat.status == StepStatus::Failed;
    let agent_asks = match agent_state(main, beat.thread.as_ref()) {
        Some(ThreadState::NeedsInput) if beat.kind == StepKind::Agent && under => Some("Asks you"),
        Some(ThreadState::NeedsApproval) if beat.kind == StepKind::Agent && under => {
            Some("waits for your approval")
        }
        _ => None,
    };
    let needs = (under && (asks || beat.kind == StepKind::Ask)) || agent_asks.is_some();
    let quiet = matches!(
        beat.kind,
        StepKind::Sleep | StepKind::Wait | StepKind::Queue
    );
    let mark = if failed {
        Mark::Failed
    } else if needs {
        Mark::Input
    } else if under && quiet {
        Mark::Quiet
    } else if under {
        Mark::Working
    } else {
        Mark::Done
    };
    let verb = under
        .then(|| {
            if let Some(asks) = agent_asks {
                return Some(asks.to_owned());
            }
            if let Some(child) = child {
                return Some(list::state(child).0.to_owned());
            }
            match beat.kind {
                StepKind::Agent => Some(
                    match agent_state(main, beat.thread.as_ref()) {
                        Some(ThreadState::Starting) => "starting",
                        _ => "working",
                    }
                    .to_owned(),
                ),
                StepKind::Ask => asks.then(|| "Asks you".to_owned()),
                StepKind::Sleep => Some(wakes(beat, now)),
                StepKind::Wait => Some("waiting".to_owned()),
                StepKind::Queue => Some(queued(beat)),
                StepKind::Step => Some("running".to_owned()),
            }
        })
        .flatten();
    let verb_color = if needs {
        look.waiting
    } else if quiet {
        look.muted
    } else {
        look.working
    };
    let said = feed::summary(&beat.result, beat.said.as_deref()).0;
    let aside = if failed {
        Some(feed::one_line(beat.detail.as_deref().unwrap_or("failed")))
    } else if under {
        None
    } else if let Some(child) = child {
        Some(list::state(child).0.to_owned())
    } else {
        match beat.kind {
            StepKind::Agent => said.as_deref().map(feed::one_line),
            StepKind::Ask => Some(match feed::answer(&beat.result) {
                Some(answer) => match answer.by {
                    Some(by) => format!("{by} said {}", answer.choice),
                    None => format!("You said {}", answer.choice),
                },
                None => feed::withdrawal(&beat.result).map_or_else(
                    || "nobody answered".to_owned(),
                    |(by, _)| format!("withdrawn by {by}"),
                ),
            }),
            StepKind::Sleep | StepKind::Wait | StepKind::Queue => None,
            StepKind::Step => list::result_lines(&beat.result).into_iter().next().map(
                |(label, value)| match label {
                    Some(label) => format!("{label}: {value}"),
                    None => value,
                },
            ),
        }
    };
    let note = aside.or_else(|| {
        (beat.kind == StepKind::Agent && (under || said.is_none()))
            .then(|| model(main, beat.thread.as_ref()))
            .flatten()
    });
    Line {
        key: feed::step_key(&beat.name),
        mark,
        lead: (beat.kind == StepKind::Agent)
            .then(|| agent_logo(look, main, beat.thread.as_ref()))
            .flatten(),
        name: beat.title().to_owned(),
        note,
        note_color: if failed { look.failed } else { look.muted },
        verb: verb.map(|verb| (verb, verb_color)),
        time: Some(feed::step_time(beat.elapsed())),
        sub,
    }
}

fn quick_name(steps: &[Step]) -> String {
    let names: Vec<&str> = steps.iter().map(|step| step.name.as_str()).collect();
    match names.as_slice() {
        [one] => (*one).to_owned(),
        [one, two] => format!("{one}, {two}"),
        [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
        [] => String::new(),
    }
}

fn end_word(status: Status) -> &'static str {
    match status {
        Status::Completed => "Finished",
        Status::Stopped => "Stopped",
        Status::Skipped => "Skipped",
        _ => "Cancelled",
    }
}

/// The child run a beat invoked, as the list has it.
fn child_of<'a>(node: &'a Node, beat: &Beat) -> Option<&'a Node> {
    let child = beat.child.as_ref()?;
    node.children.iter().find(|one| one.run.id == child.id)
}

pub(super) fn view(
    app: &App,
    main: &Main,
    dark: bool,
    snapshot: &Snapshot,
    node: &Node,
    back: Option<El>,
) -> El {
    let look = app.look(dark);
    let run = &node.run;
    let detail = main.workflow_detail();
    // An ended run's last step can still read as running; it ran until the run ended.
    let now = run.ended.unwrap_or(app.now);
    let (word, state) = list::state(node);
    let ran = match run.ended {
        Some(ended) => format!("took {}", duration(ended - run.started)),
        None => format!(
            "{} so far",
            duration(feed::whole_seconds(now - run.started))
        ),
    };
    let (letters, shade) = list::chip(&run.workflow);
    // Sky, violet, amber, emerald, rose.
    let shade = look.project([10, 13, 3, 7, 17][shade % 5]);
    let parent = run
        .parent
        .as_deref()
        .and_then(|id| snapshot.run(id))
        .map(|parent| {
            let id = parent.id.clone();
            row().child(
                row()
                    .key("workflow-parent")
                    .role("button")
                    .focusable(true)
                    .label(format!("Part of {}", parent.title))
                    .radius(4.0)
                    .hover_fill(look.hover)
                    .child(
                        text(format!("Part of {}", parent.title))
                            .font(TINY)
                            .color(look.muted),
                    )
                    .on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.open_workflow_run(&id);
                        }
                    }),
            )
        });
    let references = detail.map_or(&[][..], |detail| &detail.references[..]);
    let beside = main.workflow_beside();
    let chips = list::touched(node, references)
        .into_iter()
        .map(|reference| {
            let open = beside.is_some_and(|shown| shown.same(reference));
            chip(look, reference, open)
        })
        .collect::<Vec<_>>();
    let header = col()
        .key("workflow-header")
        .gap(4.0)
        .children(back)
        .children(parent)
        .child(
            row()
                .key("workflow-title")
                .gap(8.0)
                .items_start()
                .child(
                    text(run.title.clone())
                        .font(TITLE)
                        .color(look.title)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    text(word)
                        .role("status")
                        .font(TINY_MEDIUM)
                        .color(tone(look, state)),
                )
                .children(run.ended.is_none().then(|| stop(look, main, run))),
        )
        .child(
            row()
                .key("workflow-meta")
                .gap(10.0)
                .flex_wrap()
                .items_center()
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(
                            el().size(16.0, 16.0)
                                .radius(4.0)
                                .center()
                                .fill(shade.alpha(0.15))
                                .child(text(letters).font(crate::look::BADGE).color(shade)),
                        )
                        .child(text(run.workflow.clone()).font(TINY).color(look.muted)),
                )
                .child(
                    text(format!("started {}", ago(run.started, app.now)))
                        .font(TINY)
                        .color(look.muted),
                )
                .children(
                    (run.status != Status::Paused).then(|| text(ran).font(TINY).color(look.muted)),
                )
                .children(run.retired.then(|| {
                    text("its version is no longer registered")
                        .font(TINY)
                        .color(look.muted)
                })),
        )
        .children((!chips.is_empty()).then(|| {
            row()
                .key("workflow-chips")
                .gap(6.0)
                .flex_wrap()
                .pt(4.0)
                .children(chips)
        }));
    let questions = node
        .questions
        .iter()
        // Over a question, the decision stands there, not here.
        .filter(|_| !main.workflow_run_open())
        .map(|question| question_card(look, main, question, app.now))
        .collect::<Vec<_>>();
    let body = match detail {
        None => match main.workflow_detail_error() {
            Some(error) => text(error.to_owned()).font(TINY).color(look.failed).wrap(),
            None => text("Loading steps…")
                .font(TINY)
                .color(look.muted)
                .role("status"),
        },
        Some(detail) => steps(app, main, dark, node, detail, now),
    };
    col()
        .key("workflow-run")
        .role("article")
        .label(run.title.clone())
        .px(20.0)
        .pt(16.0)
        .pb(32.0)
        .gap(16.0)
        .child(header)
        .children(main.run_problem(&run.id).map(|problem| {
            text(problem.to_owned())
                .key("workflow-problem")
                .role("alert")
                .font(TINY)
                .color(look.failed)
                .wrap()
        }))
        .children(questions)
        .child(col().key("workflow-body").child(body))
}

/// Cancels the run, once a person has said so.
fn stop(look: &Look, main: &Main, run: &Run) -> El {
    let (id, title) = (run.id.clone(), run.title.clone());
    Button::new("Stop".to_owned())
        .variant(Variant::DestructiveOutline)
        .size(Size::Micro)
        .disabled(main.run_is_busy(&run.id))
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.ask_cancel_run(&id, &title);
            }
        })
        .key("workflow-stop")
}

fn resume(look: &Look, main: &Main, run: &Run) -> El {
    let id = run.id.clone();
    let busy = main.run_is_busy(&run.id);
    Button::new(if busy { "Resuming…" } else { "Resume" }.to_owned())
        .variant(Variant::Default)
        .size(Size::Micro)
        .disabled(busy || run.retired)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.resume_run(&id);
            }
        })
        .key("workflow-resume")
}

/// A question the run waits on.
fn question_card(look: &Look, main: &Main, question: &Arc<Question>, now: Millis) -> El {
    let asked = list::asked(question);
    col()
        .key(format!("workflow-asks-{}", question.name))
        .padding(12.0)
        .gap(6.0)
        .radius(values::ROW_CARD)
        .border(1.0, look.waiting.alpha(0.4))
        .fill(look.waiting.alpha(0.06))
        .child(
            row()
                .gap(8.0)
                .flex_wrap()
                .child(text("Needs you").font(TINY_MEDIUM).color(look.waiting))
                .child(
                    text(format!("asked {}", ago(question.asked, now)))
                        .font(TINY)
                        .color(look.muted),
                )
                .child(text("the run waits for you").font(TINY).color(look.muted)),
        )
        .child(
            text(asked.title.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .children(
            asked
                .body
                .as_ref()
                .map(|body| prose(look, format!("workflow-asks-body-{}", question.name), body)),
        )
        .children(links(look, &asked.links))
        .child(asks::card(look, main, question, &asked))
}

/// The steps so far, and what the one in view came to.
fn steps(
    app: &App,
    main: &Main,
    dark: bool,
    node: &Node,
    detail: &talia_native_client::workflows::Detail,
    now: Millis,
) -> El {
    let look = app.look(dark);
    let run = &detail.run;
    let children = list::children(node, &detail.children);
    let rows = feed::rows(run, &detail.steps, &children, now);
    let asked: Vec<String> = node.questions.iter().map(|one| one.name.clone()).collect();
    let paused = feed::paused_at(&rows, run.status);
    // A question whose step is not in the list yet still shows.
    let loose: Vec<&Question> = node
        .questions
        .iter()
        .map(|one| &**one)
        .filter(|question| {
            !feed::beats(&rows).any(|beat| {
                beat.kind == StepKind::Ask
                    && beat.status == StepStatus::Running
                    && beat.name == question.name
            })
        })
        .collect();
    let paused_apart = run.status == Status::Paused && paused.is_none();
    let keys: Vec<String> = rows
        .iter()
        .filter_map(|row| match row {
            feed::Row::Quick { steps, .. } => Some(feed::quick_key(steps)),
            _ => None,
        })
        .chain(feed::beats(&rows).map(|beat| feed::step_key(&beat.name)))
        .collect();
    let picked = main
        .workflow_step()
        .filter(|key| {
            keys.iter().any(|one| one == key)
                || *key == feed::PAUSE_KEY && paused_apart
                || *key == feed::END_KEY && run.ended.is_some()
        })
        .map(str::to_owned);
    let shown = picked.clone().or_else(|| feed::focus(&rows, run, &asked));
    // While a question waits, what led up to it is shown.
    let shown = shown.map(|shown| {
        let asks = shown.starts_with("question:")
            || feed::beats(&rows).any(|beat| {
                feed::step_key(&beat.name) == shown
                    && beat.kind == StepKind::Ask
                    && beat.status == StepStatus::Running
            });
        if !asks || picked.is_some() {
            return shown;
        }
        let ran = |beat: &&Beat| beat.status != StepStatus::Running;
        let latest = feed::beats(&rows)
            .filter(|beat| beat.kind == StepKind::Agent)
            .filter(ran)
            .max_by_key(|beat| beat.end);
        let other = feed::beats(&rows)
            .filter(ran)
            .filter(|beat| beat.kind == StepKind::Step)
            .last();
        latest
            .or(other)
            .map_or(shown, |beat| feed::step_key(&beat.name))
    });
    let current = |key: &str| shown.as_deref() == Some(key);
    let is_picked = |key: &str| picked.as_deref() == Some(key);
    let put = |line_: Line| {
        let (picked, current) = (is_picked(&line_.key), current(&line_.key));
        line(look, line_, picked, current)
    };
    let mut items: Vec<El> = Vec::new();
    for row_ in &rows {
        match row_ {
            feed::Row::Quick { steps, start, end } => items.push(put(Line {
                key: feed::quick_key(steps),
                mark: Mark::Done,
                lead: None,
                name: quick_name(steps),
                note: None,
                note_color: look.muted,
                verb: None,
                time: Some(feed::step_time((end - start).max(0))),
                sub: false,
            })),
            feed::Row::Together(beats) => {
                let running = beats
                    .iter()
                    .filter(|beat| beat.status == StepStatus::Running)
                    .count();
                items.push(
                    row()
                        .h(30.0)
                        .pl(4.0)
                        .gap(8.0)
                        .items_center()
                        .child(mark(
                            look,
                            if running > 0 {
                                Mark::Working
                            } else {
                                Mark::Done
                            },
                        ))
                        .child(
                            text(format!("{} in parallel", beats.len()))
                                .font(SMALL)
                                .color(look.muted)
                                .grow(1.0),
                        )
                        .children((running > 0).then(|| {
                            text(format!("{running} running"))
                                .font(TINY)
                                .color(look.working)
                        })),
                );
                for beat in beats {
                    let asks = asked.contains(&beat.name);
                    let child = child_of(node, beat);
                    items.push(put(beat_line(look, main, beat, child, asks, now, true)));
                }
            }
            feed::Row::Beat(beat) => {
                let asks = asked.contains(&beat.name);
                let child = child_of(node, beat);
                items.push(put(beat_line(look, main, beat, child, asks, now, false)));
            }
        }
    }
    for question in &loose {
        items.push(put(Line {
            key: format!("question:{}", question.name),
            mark: Mark::Input,
            lead: None,
            name: question.name.clone(),
            note: None,
            note_color: look.muted,
            verb: Some(("Asks you".to_owned(), look.waiting)),
            time: None,
            sub: false,
        }));
    }
    if paused_apart {
        items.push(put(Line {
            key: feed::PAUSE_KEY.to_owned(),
            mark: Mark::Failed,
            lead: None,
            name: "Paused".to_owned(),
            note: None,
            note_color: look.muted,
            verb: None,
            time: None,
            sub: false,
        }));
    }
    // A finished run needs no closing row: the header says so.
    if run.ended.is_some() && run.status != Status::Completed {
        items.push(put(Line {
            key: feed::END_KEY.to_owned(),
            mark: Mark::Ended,
            lead: None,
            name: end_word(run.status).to_owned(),
            note: run.detail.clone(),
            note_color: look.muted,
            verb: None,
            time: None,
            sub: false,
        }));
    }
    let timeline = col()
        .key("workflow-timeline")
        .role("group")
        .label("Steps so far")
        .w(TIMELINE)
        .max_w_full()
        .gap(2.0)
        .children(items);
    let panel = panel(app, main, dark, node, detail, &rows, shown.as_deref(), now);
    row()
        .gap(20.0)
        .flex_wrap()
        .items_start()
        .child(timeline)
        .child(
            col()
                .key("workflow-happened")
                .role("group")
                .label("What happened")
                .grow(1.0)
                .flex_basis(260.0)
                .min_w(0.0)
                .pl(16.0)
                .border_sides([0.0, 0.0, 0.0, 1.0], look.line)
                .child(panel),
        )
}

#[expect(clippy::too_many_arguments, reason = "what one card can need")]
fn panel(
    app: &App,
    main: &Main,
    dark: bool,
    node: &Node,
    detail: &talia_native_client::workflows::Detail,
    rows: &[feed::Row],
    shown: Option<&str>,
    now: Millis,
) -> El {
    let look = app.look(dark);
    let run = &detail.run;
    let nothing = || text("Nothing yet.").font(TINY).color(look.muted);
    let Some(shown) = shown else {
        return nothing();
    };
    let paused = feed::paused_at(rows, run.status);
    if let Some(beat) = feed::beats(rows).find(|beat| feed::step_key(&beat.name) == shown) {
        let card = beat_card(app, main, dark, beat, child_of(node, beat), now);
        let pause = paused
            .is_some_and(|paused| std::ptr::eq(paused, beat))
            .then(|| {
                let reason = beat.detail.as_deref().or(run.detail.as_deref());
                pause_card(
                    look,
                    main,
                    detail,
                    Some(&beat.name),
                    beat.attempts,
                    reason,
                    app.now,
                )
            });
        return (col().gap(12.0).children(pause)).child(col().key("workflow-card").child(card));
    }
    if let Some(steps) = rows.iter().find_map(|row| match row {
        feed::Row::Quick { steps, .. } if feed::quick_key(steps) == shown => Some(steps),
        _ => None,
    }) {
        return col().gap(8.0).children(steps.iter().map(|step| {
            col()
                .gap(2.0)
                .child(text(step.name.clone()).font(SMALL_MEDIUM).color(look.text))
                .children(facts(look, main, list::result_lines(&step.result)))
        }));
    }
    if shown == feed::PAUSE_KEY {
        return pause_card(
            look,
            main,
            detail,
            None,
            run.pauses,
            run.detail.as_deref(),
            app.now,
        );
    }
    if shown == feed::END_KEY && run.ended.is_some() {
        let why = (run.status != Status::Completed)
            .then(|| run.detail.clone())
            .flatten();
        return col()
            .gap(8.0)
            .child(card_head(
                look,
                end_word(run.status),
                vec![ago(run.ended.unwrap_or(run.updated), app.now)],
                None,
            ))
            .children(why.map(|why| text(why).font(SMALL).color(look.text).wrap()))
            .children(facts(look, main, list::result_lines(&run.result)));
    }
    nothing()
}

fn card_head(look: &Look, name: &str, sub: Vec<String>, action: Option<El>) -> El {
    col()
        .gap(2.0)
        .child(
            row()
                .gap(8.0)
                .items_start()
                .child(
                    text(name.to_owned())
                        .font(TITLE)
                        .color(look.title)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .children(action),
        )
        .children((!sub.is_empty()).then(|| {
            row().gap(10.0).flex_wrap().children(
                sub.into_iter()
                    .map(|part| text(part).font(TINY).color(look.muted))
                    .collect::<Vec<_>>(),
            )
        }))
}

/// What a step left behind: a sentence, or names and values.
fn facts(look: &Look, main: &Main, lines: Vec<(Option<String>, String)>) -> Option<El> {
    let labels = lines.iter().filter_map(|(label, _)| label.as_deref());
    let named = super::names(main, labels, SMALL);
    (!lines.is_empty()).then(|| {
        col()
            .gap(4.0)
            .children(lines.into_iter().map(|(label, value)| {
                match label {
                    Some(label) => row()
                        .gap(12.0)
                        .items_start()
                        .child(
                            text(label)
                                .font(SMALL)
                                .color(look.muted)
                                .truncate()
                                .w(named),
                        )
                        .child(
                            text(value)
                                .font(SMALL)
                                .color(look.text)
                                .wrap()
                                .grow(1.0)
                                .min_w(0.0),
                        ),
                    None => text(value).font(SMALL).color(look.text).wrap(),
                }
            }))
    })
}

fn pause_card(
    look: &Look,
    main: &Main,
    detail: &talia_native_client::workflows::Detail,
    name: Option<&str>,
    attempts: u64,
    reason: Option<&str>,
    now: Millis,
) -> El {
    let run = &detail.run;
    let next = match run.resumes {
        _ if run.retired => {
            "cannot go on until its workflow version is registered again".to_owned()
        }
        None => "waits for you to resume it".to_owned(),
        Some(at) if at > now => format!(
            "tries again by itself in {}",
            duration(feed::whole_seconds(at - now))
        ),
        Some(_) => "about to try again by itself".to_owned(),
    };
    let tries = (attempts > 0).then(|| nth_try(attempts));
    let head = name.map_or_else(|| "Paused".to_owned(), |name| format!("Paused at {name}"));
    let kept = detail
        .steps
        .iter()
        .any(|step| step.status == StepStatus::Completed);
    col()
        .key("workflow-paused")
        .role("group")
        .label("Why it paused")
        .padding(12.0)
        .gap(8.0)
        .radius(values::ROW_CARD)
        .border(1.0, look.failed.alpha(0.4))
        .fill(look.failed.alpha(0.06))
        .child(card_head(
            look,
            &head,
            tries
                .into_iter()
                .chain([ago(run.updated, now), next])
                .collect(),
            (run.status == Status::Paused).then(|| resume(look, main, run)),
        ))
        .children(reason.map(|reason| text(reason.to_owned()).font(SMALL).color(look.text).wrap()))
        .children(kept.then(|| {
            text("Only the failed step runs again; what finished before it is kept.")
                .font(TINY)
                .color(look.muted)
                .wrap()
        }))
}

fn nth_try(count: u64) -> String {
    let ending = match (count % 10, count % 100) {
        (1, rest) if rest != 11 => "st",
        (2, rest) if rest != 12 => "nd",
        (3, rest) if rest != 13 => "rd",
        _ => "th",
    };
    format!("{count}{ending} try")
}

fn note(look: &Look, name: &str, sub: Vec<String>, body: Option<El>) -> El {
    col()
        .gap(8.0)
        .child(card_head(look, name, sub, None))
        .children(body)
}

fn beat_card(
    app: &App,
    main: &Main,
    dark: bool,
    beat: &Beat,
    child: Option<&Node>,
    now: Millis,
) -> El {
    let look = app.look(dark);
    let under = beat.status == StepStatus::Running;
    let length = duration(beat.elapsed());
    let tries = (beat.attempts > 1).then(|| nth_try(beat.attempts));
    if let Some(run) = &beat.child {
        let id = run.id.clone();
        let sub = match child {
            Some(child) => vec![child.run.workflow.clone(), list::state(child).0.to_owned()],
            None => vec![run.workflow.clone(), length],
        };
        let open = small_button(look, "workflow-open-child", "Open run", move |main| {
            main.open_workflow_run(&id);
        });
        return card_head(look, &run.title, sub, Some(open));
    }
    match beat.kind {
        StepKind::Agent => agent_card(app, main, dark, beat),
        StepKind::Ask => answer_card(look, beat, length),
        StepKind::Sleep if under => card_head(look, &beat.name, vec![wakes(beat, now)], None),
        StepKind::Sleep => note(look, &beat.name, vec!["slept".to_owned(), length], None),
        StepKind::Wait if under => {
            card_head(look, &beat.name, vec![format!("{length} so far")], None)
        }
        StepKind::Wait => note(look, &beat.name, vec!["waited".to_owned(), length], None),
        StepKind::Queue if under => card_head(look, &beat.name, vec![queued(beat), length], None),
        StepKind::Queue => note(look, &beat.name, vec!["queued".to_owned(), length], None),
        StepKind::Step if under => {
            let sub = [format!("running for {length}")]
                .into_iter()
                .chain(tries)
                .collect();
            card_head(look, &beat.name, sub, None)
        }
        StepKind::Step => {
            let failed = (beat.status == StepStatus::Failed).then(|| "failed".to_owned());
            let sub = failed.into_iter().chain([length]).chain(tries).collect();
            let lines = facts(look, main, list::result_lines(&beat.result));
            note(look, &beat.name, sub, lines)
        }
    }
}

fn answer_card(look: &Look, beat: &Beat, length: String) -> El {
    if let Some((by, reason)) = feed::withdrawal(&beat.result) {
        let words = match reason {
            Some(reason) => format!("Withdrawn by {by}: {reason}"),
            None => format!("Withdrawn by {by}."),
        };
        let body = text(words).font(SMALL).color(look.text).wrap();
        return note(
            look,
            &beat.name,
            vec!["withdrawn".to_owned(), length],
            Some(body),
        );
    }
    let Some(answer) = feed::answer(&beat.result) else {
        let sub = if beat.status == StepStatus::Running {
            vec![length]
        } else {
            vec!["nobody answered".to_owned(), length]
        };
        return note(look, &beat.name, sub, None);
    };
    let who = answer.by.unwrap_or_else(|| "You".to_owned());
    let words = match answer.reason {
        Some(reason) => format!("{who} said {}: {reason}", answer.choice),
        None => format!("{who} said {}.", answer.choice),
    };
    let body = text(words).font(SMALL).color(look.text).wrap();
    note(look, &beat.name, vec![length], Some(body))
}

fn agent_card(app: &App, main: &Main, dark: bool, beat: &Beat) -> El {
    let look = app.look(dark);
    let under = beat.status == StepStatus::Running;
    let (said, numbers) = feed::summary(&beat.result, beat.said.as_deref());
    let live = under.then(|| {
        match agent_state(main, beat.thread.as_ref()) {
            Some(ThreadState::NeedsInput) => "Asks you",
            Some(ThreadState::NeedsApproval) => "waits for your approval",
            Some(ThreadState::Starting) => "starting",
            _ => "working",
        }
        .to_owned()
    });
    let elsewhere = beat
        .thread
        .as_ref()
        .and_then(|thread| thread.environment.clone())
        .map(|environment| format!("on {environment}"));
    let sub = model(main, beat.thread.as_ref())
        .into_iter()
        .chain(live)
        .chain([duration(beat.elapsed())])
        .chain((beat.attempts > 1).then(|| nth_try(beat.attempts)))
        .chain(elsewhere)
        .collect();
    // A thread on another machine cannot be opened here.
    let open = beat
        .thread
        .as_ref()
        .filter(|thread| thread.environment.is_none())
        .map(|thread| {
            let id = thread.thread.clone();
            let label = if under { "Watch live" } else { "Transcript" };
            small_button(look, "workflow-open-thread", label, move |main| {
                main.open_thread(&id);
            })
        });
    let failure = (beat.status == StepStatus::Failed)
        .then(|| beat.detail.clone())
        .flatten()
        .map(|why| {
            row()
                .gap(6.0)
                .items_start()
                .child(icon(&icons::ERROR, 14.0).color(look.failed))
                .child(
                    text(why)
                        .font(SMALL)
                        .color(look.failed)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
        });
    let said = said.map(|said| {
        let shortened = said
            .char_indices()
            .nth(SAID_SHOWN)
            .map(|(at, _)| format!("{}…", &said[..at]));
        let words = shortened.unwrap_or(said);
        col()
            .pt(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .child(prose(look, format!("workflow-said-{}", beat.name), &words))
    });
    let numbers = facts(
        look,
        main,
        numbers
            .into_iter()
            .map(|(label, value)| (Some(label), value))
            .collect(),
    );
    col()
        .key("workflow-agent")
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .items_start()
                .child(
                    agent_logo(look, main, beat.thread.as_ref()).unwrap_or_else(|| {
                        let color = if under { look.working } else { look.muted };
                        icon(&icons::AGENT, 16.0).color(color)
                    }),
                )
                .child(card_head(look, &beat.name, sub, open).grow(1.0).min_w(0.0)),
        )
        .children(failure)
        .children(said)
        .children(numbers)
}
