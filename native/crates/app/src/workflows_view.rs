//! The workflows page (`WorkflowsPage`, `WorkflowInbox`): the list of runs or of the questions
//! that wait, and beside it the picked run (`run.rs`) or question.

pub(crate) mod about;
mod asks;
mod beside;
mod files;
pub(crate) mod in_thread;
pub(crate) mod keys;
pub(crate) mod opening;
mod pickers;
mod run;

use std::sync::Arc;

use rune::{Color, El, Icon, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, TextInput};
use talia_native_client::time::{Millis, age};
use talia_native_client::workflows::list::{self, Node, Row, Tone};
use talia_native_client::workflows::{Reference, Snapshot};

use crate::app::workflows::{Deciding, Scope};
use crate::app::{App, Main, Parting, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::sign_in_view::{button, over_window, strong, words};
use crate::tables;
use crate::tabs_view;

/// The list beside the picked run.
const LIST: f32 = 420.0;
/// Dots of a row's track of steps.
const SLOTS: usize = 8;

/// Lucide's "workflow".
pub(crate) static WORKFLOW: Icon = Icon {
    name: "talia-workflow",
    view: 16.0,
    body: concat!(
        r#"<g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" "#,
        r#"stroke-linejoin="round"><rect x="2" y="2" width="5" height="5" rx="1.25"/>"#,
        r#"<path d="M4.5 7v2.5a2 2 0 0 0 2 2H9"/>"#,
        r#"<rect x="9" y="9" width="5" height="5" rx="1.25"/></g>"#
    ),
};

/// The page in its pane.
pub fn page(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    // At the right of the tabs, in the window's bar where the pane is an upper one.
    let header = row()
        .key("workflows-bar")
        .h(crate::pages_view::bar(main))
        .px(4.0)
        .gap(8.0)
        .items_center()
        .window_drag();
    // The lists of the pickers, which lie over the page.
    let mut layer = Vec::new();
    let header = if main.workflows_on() && main.definitions_shown() {
        header.children(files::header(look, main))
    } else {
        let definitions = main.workflows().map(|_| {
            small_button(look, "workflows-definitions", "Definitions", |main| {
                main.open_definitions();
            })
        });
        header
            .children(pickers::servers(app, look, main, &mut layer))
            .children(main.workflows().map(|_| scopes(look, main)))
            .children(definitions)
    };
    let panel = col()
        .key("workflows")
        .role("main")
        .label("Workflows")
        .grow(1.0)
        .min_h(0.0)
        .corners(tabs_view::corners(main))
        .fill(look.panel)
        .clip_rounded(12.0)
        .child(content(app, main, dark, &mut layer));
    col()
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .child(tabs_view::top(app, main, dark).child(header))
        .child(panel)
        .children(layer)
}

/// The question before a run is cancelled.
pub fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let width = 400.0_f32.min(window.0 - 32.0);
    if let Some((_, title)) = main.cancelling_run() {
        return Some(confirm(
            look,
            width,
            [
                "cancel-run",
                "workflow-stop",
                &format!("Cancel {title}?"),
                "Its agents stop and the run cannot be resumed.",
            ],
            |main| main.answer_cancel_run(false),
            |main| main.answer_cancel_run(true),
        ));
    }
    if let Some(file) = main.deleting_definition() {
        return Some(confirm(
            look,
            width,
            [
                "delete-definition",
                "definition-delete",
                &format!("Delete {file}?"),
                "The workflows it defines can no longer be started.",
            ],
            |main| main.answer_delete_definition(false),
            |main| main.answer_delete_definition(true),
        ));
    }
    main.leaving_definition().then(|| {
        confirm(
            look,
            width,
            [
                "leave-definition",
                "definition-leave",
                "Leave without saving?",
                "Your changes to this file are lost.",
            ],
            |main| main.answer_leave_definition(false),
            |main| main.answer_leave_definition(true),
        )
    })
}

/// Before the app or its window goes with a definition file that is not saved.
pub fn parting(app: &App, look: &Look, window: (f32, f32)) -> Option<El> {
    let parting = app.parting()?;
    let title = match parting {
        Parting::Quit => "Quit without saving?",
        Parting::Close => "Close without saving?",
    };
    let about = format!(
        "Not saved, and what was written is lost: {}.",
        app.parting_drafts().join(", ")
    );
    let choice = |key: &str, label: &str, variant: ButtonVariant, yes: bool| {
        Button::new(label.to_owned())
            .variant(variant)
            .control_size(ControlSize::Small)
            .on_press(move |app: &mut App, tx: &mut Tx| app.answer_parting(yes, tx))
            .build(&look.kit)
            .key(key.to_owned())
    };
    let card = col()
        .key("leave-app")
        .role("dialog")
        .label(title)
        .w(400.0_f32.min(window.0 - 32.0))
        .padding(20.0)
        .gap(14.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal_tx(true, |app: &mut App, tx: &mut Tx| {
            app.answer_parting(false, tx)
        })
        .child(strong(look, title.to_owned()))
        .child(words(look, &about))
        .child(
            row()
                .gap(8.0)
                .justify_end()
                .child(choice(
                    "parting-no",
                    "Cancel",
                    ButtonVariant::Neutral,
                    false,
                ))
                .child(choice(
                    "parting-yes",
                    "Confirm",
                    ButtonVariant::Danger,
                    true,
                )),
        );
    Some(
        col()
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}

/// A question with "Cancel" and "Confirm" (`ConfirmDialogHost`). The words are the dialog's name,
/// the keys' start, what is asked and what it does.
fn confirm(
    look: &Look,
    width: f32,
    [name, key, title, about]: [&str; 4],
    no: fn(&mut Main),
    yes: fn(&mut Main),
) -> El {
    let content = col()
        .gap(14.0)
        .child(
            col()
                .gap(4.0)
                .child(strong(look, title.to_owned()))
                .child(words(look, about)),
        )
        .child(
            row()
                .gap(8.0)
                .justify_end()
                .child(button(
                    look,
                    &format!("{key}-no"),
                    "Cancel",
                    ButtonVariant::Neutral,
                    false,
                    no,
                ))
                .child(button(
                    look,
                    &format!("{key}-yes"),
                    "Confirm",
                    ButtonVariant::Danger,
                    false,
                    yes,
                )),
        );
    over_window(look, name, width, no, content)
}

/// "Needs you" and "All runs".
fn scopes(look: &Look, main: &Main) -> El {
    let one = |key: &str, label: &str, scope: Scope| {
        let on = main.workflows_scope() == scope;
        let tab = row()
            .key(key.to_owned())
            .role("button")
            .focusable(true)
            .checked(on)
            .label(label.to_owned())
            .checked(on)
            .h(24.0)
            .px(10.0)
            .radius(6.0)
            .items_center()
            .child(text(label.to_owned()).font(TINY_MEDIUM).color(if on {
                look.title
            } else {
                look.muted
            }))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.set_workflows_scope(scope);
                }
            });
        if on {
            tab.fill(look.raised).border(1.0, look.line)
        } else {
            tab.hover_fill(look.hover)
        }
    };
    row()
        .key("workflows-scopes")
        .role("group")
        .label("How to show workflows")
        .gap(2.0)
        .child(one("workflows-needs-you", "Needs you", Scope::NeedsYou))
        .child(one("workflows-all", "All runs", Scope::All))
}

/// What stands where there are no runs.
fn empty(look: &Look, title: &str, about: &str) -> El {
    col()
        .grow(1.0)
        .padding(24.0)
        .gap(6.0)
        .items_center()
        .justify_center()
        .child(icon(&WORKFLOW, 20.0).color(look.muted))
        .child(text(title.to_owned()).font(TITLE).color(look.title))
        .child(
            text(about.to_owned())
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .max_w(380.0)
                .wrap(),
        )
}

fn content(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) -> El {
    let look = app.look(dark);
    if !main.workflows_on() {
        return empty(
            look,
            "Workflows are off",
            "Turn them on for this server in Settings → Labs.",
        );
    }
    if let Some(reason) = main.workflows_lost() {
        return empty(look, "Could not load workflow runs", reason);
    }
    if main.definitions_shown() {
        return files::view(app, main, dark);
    }
    let Some(snapshot) = main.workflows() else {
        return empty(look, "Loading workflow runs…", "").role("status");
    };
    let problem = snapshot.problem.as_ref().map(|_| {
        row()
            .key("workflows-problem")
            .role("alert")
            .px(16.0)
            .py(8.0)
            .gap(6.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(
                text("A workflow file has a problem.")
                    .font(TINY_MEDIUM)
                    .color(look.failed),
            )
            .child(
                text("The last version that did keeps running.")
                    .font(TINY)
                    .color(look.muted)
                    .grow(1.0),
            )
            .child(small_button(
                look,
                "workflows-open-definitions",
                "Open the files",
                |main| main.open_definitions(),
            ))
    });
    if snapshot.runs.is_empty() && snapshot.workflows.is_empty() {
        // What follows a part that is only sometimes there has a key, so that a press on it is
        // not lost when that part comes.
        let none = empty(
            look,
            "No workflow runs yet",
            "A workflow ties agents, code, schedules and questions to you into one run that \
                 survives restarts. Write one under Definitions, or ask an agent to.",
        );
        let none = none.key("workflows-empty");
        return col().grow(1.0).min_h(0.0).children(problem).child(none);
    }
    let (rows, skipped) = main.workflow_rows();
    let narrow = main.workflows_narrow();
    let open = narrow && main.workflows_detail_open();
    let list = (!open).then(|| {
        let column = list_column(app, main, dark, snapshot, &rows, skipped, layer);
        if narrow {
            column.grow(1.0).min_w(0.0)
        } else {
            column
                .w(LIST)
                .min_w(300.0)
                .shrink()
                .border_sides([0.0, 1.0, 0.0, 0.0], look.line)
        }
    });
    let detail = (!narrow || open).then(|| detail(app, main, dark, snapshot, rows.is_empty()));
    col().grow(1.0).min_h(0.0).children(problem).child(
        row()
            .key("workflows-columns")
            .grow(1.0)
            .min_h(0.0)
            .on_layout(|app: &mut App, [_, _, width, _]| {
                if let Some(main) = app.main_mut() {
                    main.set_workflows_width(width);
                }
            })
            .children(list)
            .children(detail),
    )
}

fn list_column(
    app: &App,
    main: &Main,
    dark: bool,
    snapshot: &Snapshot,
    rows: &[Row],
    skipped: usize,
    layer: &mut Vec<El>,
) -> El {
    let look = app.look(dark);
    let all = main.workflows_scope() == Scope::All;
    let filter = TextInput::new(&main.workflows.filter)
        .label(if all {
            "Filter runs"
        } else {
            "Filter questions"
        })
        .placeholder("Filter")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .clear_button_label("Clear filter")
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => &mut main.workflows.filter,
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .key("workflows-filter")
        .radius(8.0);
    let nodes = list::nodes(&snapshot.runs, &snapshot.questions);
    let picked = main.picked_workflow_row();
    let picked = picked.as_ref().map(|row| row.key.as_str());
    let body = if rows.is_empty() {
        let narrowed = !main.workflows.filter.text.trim().is_empty()
            || if all {
                main.workflow_filter().is_some()
            } else {
                main.kind_filter().is_some()
            };
        let words = match (all, !narrowed) {
            (true, true) => "Has not run yet.",
            (true, false) => "No run matches the filter.",
            (false, _) if snapshot.questions.is_empty() => "Nothing waits on you.",
            (false, _) => "No question matches the filter.",
        };
        // "Needs you" says what the filter hides, with the way to it.
        let hidden = if all || !narrowed {
            0
        } else {
            main.hidden_waiting()
        };
        let outside = (hidden > 0).then(|| {
            let waits = if hidden == 1 { "waits" } else { "wait" };
            col()
                .key("workflows-outside")
                .gap(8.0)
                .items_center()
                .child(
                    text(format!("{hidden} more {waits} outside this filter."))
                        .font(TINY)
                        .color(look.muted)
                        .wrap(),
                )
                .child(small_button(
                    look,
                    "workflows-show-all",
                    "Show all",
                    |main| {
                        main.show_every_question();
                    },
                ))
        });
        col()
            .grow(1.0)
            .px(12.0)
            .py(24.0)
            .gap(8.0)
            .items_center()
            .child(text(words).font(TINY).color(look.muted).wrap())
            .children(outside)
    } else {
        let lines = rows.iter().map(|row| {
            let node = nodes.iter().find_map(|node| node.find(&row.run_id));
            let done = match main.deciding(&row.key) {
                Deciding::Answered(choice) => Some(format!("Answered {choice}")),
                Deciding::Closed => Some("Closed elsewhere".to_owned()),
                Deciding::ClosedUnanswered => Some("Closed".to_owned()),
                _ => None,
            };
            let shown = line(
                look,
                row,
                node,
                snapshot,
                picked == Some(&*row.key),
                done,
                app.now,
            );
            col()
                .key(format!("item:{}", row.key))
                .role("listitem")
                .child(shown)
        });
        col()
            .key("workflows-rows")
            .role("list")
            .label(if all { "Runs" } else { "Questions" })
            .grow(1.0)
            .min_h(0.0)
            .px(6.0)
            .py(4.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(lines.collect::<Vec<_>>())
    };
    let waiting = snapshot.questions.len();
    let count = rows.len();
    let answered = rows
        .iter()
        .filter(|row| {
            matches!(
                main.deciding(&row.key),
                Deciding::Answered(_) | Deciding::Closed | Deciding::ClosedUnanswered
            )
        })
        .count();
    let tally = if all {
        let runs = if count == 1 { "run" } else { "runs" };
        format!("{count} {runs}    {waiting} waiting on you")
    } else {
        let left = count - answered;
        if left == 0 && answered > 0 {
            "Queue clear.".to_owned()
        } else {
            format!("{left} waiting")
        }
    };
    let skips = (all && skipped > 0).then(|| {
        let words = if main.workflows_show_skipped() {
            "Hide skipped".to_owned()
        } else {
            format!("Show {skipped} skipped")
        };
        small_button(look, "workflows-skipped", &words, |main| {
            main.toggle_skipped_runs();
        })
    });
    col()
        .key("workflows-list")
        .min_h(0.0)
        .child(
            row()
                .px(8.0)
                .py(6.0)
                .gap(6.0)
                .flex_wrap()
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
                .child(filter.grow(1.0).min_w(144.0))
                .children(pickers::row(look, main, snapshot, layer)),
        )
        .child(body)
        .child(
            row()
                .px(12.0)
                .py(6.0)
                .gap(8.0)
                .items_center()
                .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                .child(text(tally).font(TINY).color(look.muted).grow(1.0))
                .children(skips),
        )
}

pub(crate) fn small_button(
    look: &Look,
    key: &str,
    label: &str,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(label.to_owned())
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
}

fn tone(look: &Look, tone: Tone) -> Color {
    match tone {
        Tone::Input => look.waiting,
        Tone::Failed => look.failed,
        Tone::Working => look.working,
        Tone::Quiet | Tone::Done => look.muted,
    }
}

/// How long ago, as the web app writes it: `just now`, `5m ago`.
fn ago(then: Millis, now: Millis) -> String {
    match age(then, now).as_str() {
        "now" => "just now".to_owned(),
        past => format!("{past} ago"),
    }
}

/// What a kind of question is called.
fn kind_label(snapshot: &Snapshot, kind: Option<&str>) -> String {
    let declared = (snapshot.workflows.iter())
        .flat_map(|workflow| &workflow.asks)
        .find(|(one, _)| Some(one.as_str()) == kind);
    declared.map_or_else(|| "Other".to_owned(), |(_, label)| label.clone())
}

/// A run's steps as a track: done ones filled, the one it is on ringed.
fn track(look: &Look, node: &Node) -> El {
    let (_, state) = list::state(node);
    let ink = tone(look, state);
    let ended = node.run.ended.is_some();
    let filled = node
        .run
        .progress
        .done
        .min(if ended { SLOTS } else { SLOTS - 1 });
    row()
        .w(56.0)
        .justify_between()
        .items_center()
        .children((0..SLOTS).map(|index| {
            let dot = el().size(5.0, 5.0).radius(3.0);
            if !ended && index == filled {
                el().size(8.0, 8.0).radius(4.0).border(1.5, ink)
            } else if index < filled {
                dot.fill(if ended { ink } else { look.muted })
            } else {
                dot.fill(look.line)
            }
        }))
}

fn line(
    look: &Look,
    row_: &Row,
    node: Option<&Node>,
    snapshot: &Snapshot,
    picked: bool,
    done: Option<String>,
    now: Millis,
) -> El {
    let title = row_.title();
    let (words, color, since, stalled) = match (&row_.ask, node) {
        (Some(ask), _) if done.is_some() => {
            (done.unwrap_or_default(), look.muted, ask.asked, false)
        }
        (Some(ask), _) => (
            kind_label(snapshot, ask.kind.as_deref()),
            look.waiting,
            ask.asked,
            false,
        ),
        (None, Some(node)) => {
            let phase = list::phase(node, now);
            let color = match phase.tone {
                Tone::Working => look.text,
                other => tone(look, other),
            };
            (phase.text, color, phase.since, phase.stalled)
        }
        (None, None) => (String::new(), look.muted, now, false),
    };
    let glyph = match row_.run.as_ref().and_then(|run| run.subject.as_ref()) {
        Some(subject) if subject.kind == "pullRequest" => &icons::PULL_REQUEST,
        _ => &WORKFLOW,
    };
    let (key, run_id) = (row_.key.clone(), row_.run_id.clone());
    let base = row()
        .key(format!("workflow-row-{}", row_.key))
        .role("button")
        .focusable(true)
        .checked(picked)
        .label(title.clone())
        .checked(picked)
        .h(32.0)
        .px(8.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .child(icon(glyph, 14.0).color(look.muted))
        .child(
            text(title)
                .font(SMALL)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(node.map(|node| track(look, node)))
        .child(
            text(words)
                .font(TINY)
                .color(color)
                .truncate()
                .w(96.0)
                .help(if stalled {
                    "Quiet for more than 15 minutes"
                } else {
                    ""
                }),
        )
        .child(
            row()
                .w(60.0)
                .justify_end()
                .child(text(ago(since, now)).font(TINY).color(look.muted)),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.pick_workflow_row(&key, &run_id);
                main.show_workflows_detail(true);
                // The row goes from the screen; what has the keyboard would go with it.
                if main.workflows_narrow() {
                    tx.blur();
                }
            }
        });
    if picked {
        base.fill(look.card)
    } else {
        base.hover_fill(look.hover)
    }
}

fn detail(app: &App, main: &Main, dark: bool, snapshot: &Snapshot, none: bool) -> El {
    let look = app.look(dark);
    let column = col()
        .key("workflows-detail")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0);
    let Some(picked) = main
        .picked_workflow_row()
        .filter(|_| !main.kind_hides_all())
    else {
        let words = if main.workflows_scope() == Scope::NeedsYou && none {
            "Nothing here waits on you."
        } else {
            ""
        };
        return column
            .items_center()
            .justify_center()
            .child(text(words).font(SMALL).color(look.muted));
    };
    if let Some(reference) = main.workflow_beside() {
        return column
            .children(back_to_list(look, main))
            .child(beside_item(app, main, dark, snapshot, &picked, reference));
    }
    let nodes = list::nodes(&snapshot.runs, &snapshot.questions);
    let body = match &picked.ask {
        Some(ask) if !main.workflow_run_open() => question(app, main, dark, snapshot, &picked, ask),
        ask => {
            let shown = main.shown_workflow_run().unwrap_or_default();
            // A run older than the list is what was read of it.
            let read = (main.workflow_detail()).map(Node::of_detail);
            match (nodes.iter().find_map(|node| node.find(&shown))).or(read.as_ref()) {
                Some(node) => {
                    let back = ask.is_some().then(|| {
                        row().child(small_button(
                            look,
                            "workflow-to-question",
                            "Back to the question",
                            |main| main.show_workflow_run(false),
                        ))
                    });
                    run::view(app, main, dark, snapshot, node, back)
                }
                None => text("Loading the run…")
                    .font(TINY)
                    .color(look.muted)
                    .role("status")
                    .px(16.0)
                    .py(16.0),
            }
        }
    };
    let back = back_to_list(look, main);
    column.children(back).child(
        col()
            .key(format!(
                "workflow-reading-{}",
                main.shown_workflow_run().unwrap_or_default()
            ))
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body),
    )
}

/// On a narrow page the list's way back stands above what is read.
fn back_to_list(look: &Look, main: &Main) -> Option<El> {
    main.workflows_narrow().then(|| {
        let button = Button::new("Back to the list")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.show_workflows_detail(false);
                    tx.blur();
                }
            })
            .build(&look.kit)
            .key("workflow-to-list");
        row()
            .key("workflow-to-list-row")
            .px(8.0)
            .py(6.0)
            .child(button)
    })
}

/// A linked item in the place of the run or the question. The decision of a question stays
/// below it, so it can be made with the item in front of one.
fn beside_item(
    app: &App,
    main: &Main,
    dark: bool,
    snapshot: &Snapshot,
    picked: &Row,
    reference: &Reference,
) -> El {
    let look = app.look(dark);
    let ask = picked.ask.as_ref().filter(|_| !main.workflow_run_open());
    let head = ask.map(|ask| {
        col()
            .key("workflow-question-head")
            .px(20.0)
            .py(10.0)
            .gap(6.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(question_title(app, look, snapshot, picked, ask))
            .children(linked(look, main, ask))
    });
    let decide = ask.map(|ask| {
        col()
            .key("workflow-decision")
            .max_h(260.0)
            .px(20.0)
            .pb(12.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(asks::preview(look, main, ask, &list::asked(ask)))
    });
    col()
        .key("workflow-beside")
        .grow(1.0)
        .min_h(0.0)
        .children(head)
        .child(beside::view(app, main, dark, reference, ask.is_some()))
        .children(decide)
}

/// The title of a question's run, what kind of question it is and since when, and the way to the
/// run.
fn question_title(
    app: &App,
    look: &Look,
    snapshot: &Snapshot,
    picked: &Row,
    ask: &Arc<talia_native_client::workflows::Question>,
) -> El {
    let workflow = picked.run.as_ref().map(|run| run.workflow.clone());
    let title = picked
        .run
        .as_ref()
        .map_or_else(|| list::asked(ask).title, |run| run.title.clone());
    let meta = row()
        .gap(8.0)
        .flex_wrap()
        .child(
            text(kind_label(snapshot, ask.kind.as_deref()))
                .font(TINY_MEDIUM)
                .color(look.waiting),
        )
        .children(workflow.map(|name| text(name).font(TINY).color(look.muted)))
        .child(
            text(format!("asked {}", ago(ask.asked, app.now)))
                .font(TINY)
                .color(look.muted),
        );
    col()
        .key("workflow-question-title")
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .items_start()
                .child(
                    text(title)
                        .font(TITLE)
                        .color(look.title)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(small_button(
                    look,
                    "workflow-open-run",
                    "Open run",
                    |main| {
                        main.show_workflow_run(true);
                    },
                )),
        )
        .child(meta)
}

/// A chip of something a run touched. What the app has a view of opens beside the run, `open`
/// while it is there; a web address opens in the browser.
pub(crate) fn chip(look: &Look, reference: &Reference, open: bool) -> El {
    let label = reference.label();
    let title = (reference.title != label).then_some(reference.title.as_str());
    let named = match title.filter(|title| !title.is_empty()) {
        Some(title) => format!("{label} {title}"),
        None => label.clone(),
    };
    let in_app = reference.opens_in_app().then(|| reference.clone());
    let url = reference
        .url
        .clone()
        .filter(|url| url.starts_with("http://") || url.starts_with("https://"));
    let base = row()
        .key(format!("workflow-ref-{}-{}", reference.kind, reference.key))
        .h(22.0)
        .px(8.0)
        .gap(5.0)
        .max_w(260.0)
        .radius(6.0)
        .border(1.0, look.line)
        .items_center()
        .child(text(label).font(TINY).color(look.text))
        .children(title.filter(|title| !title.is_empty()).map(|title| {
            text(title.to_owned())
                .font(TINY)
                .color(look.muted)
                .truncate()
                .min_w(0.0)
        }));
    if in_app.is_none() && url.is_none() {
        return base;
    }
    let base = base
        .role("button")
        .focusable(true)
        .label(format!("Open {named}"))
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(reference) = &in_app {
                if let Some(main) = app.main_mut() {
                    main.toggle_workflow_beside(reference.clone());
                    // The chip can go from the screen with what it opens.
                    tx.blur();
                }
            } else if let Some(url) = &url {
                let opened = tx.open_url(url).is_ok();
                if let (false, Some(main)) = (opened, app.main_mut()) {
                    main.notice = Some(format!("This link cannot be opened here: {url}"));
                }
            }
        });
    if open { base.fill(look.card) } else { base }
}

/// The links under a question's title (`Linked items`): what the app shows, then what only the
/// web does. What is on the screen is not offered again.
fn linked(
    look: &Look,
    main: &Main,
    question: &talia_native_client::workflows::Question,
) -> Option<El> {
    let links = main.workflow_links(Some(question));
    let shown = main.workflow_beside();
    let in_app = (links.in_app.iter())
        .filter(|one| !shown.is_some_and(|shown| shown.same(one)))
        .map(|one| chip(look, one, false))
        .collect::<Vec<_>>();
    let external = run::links(look, &links.external);
    if in_app.is_empty() && external.is_none() {
        return None;
    }
    Some(
        row()
            .key("workflow-linked-items")
            .role("group")
            .label("Linked items")
            .gap(6.0)
            .flex_wrap()
            .items_center()
            .children(in_app)
            .children(external),
    )
}

/// Markdown of a question or of an agent's reply.
pub(crate) fn prose(look: &Look, key: String, words: &str) -> El {
    look.typeset(tables::markdown(words, false), words)
        .key(key)
        .style(look.markdown.clone())
        .selectable(true)
        .on_link_tx(|app: &mut App, url: &str, tx: &mut Tx| {
            let web = url.starts_with("http://") || url.starts_with("https://");
            let opened = web && crate::links_view::open_web(app, url, tx);
            if let (false, Some(main)) = (opened, app.main_mut()) {
                main.notice = Some(format!("This link cannot be opened here: {url}"));
            }
        })
        .on_link_secondary(crate::links_view::secondary)
        .wrap_code(true)
        .build(&look.kit)
}

/// A question, read in the run's place: what it asks, what the run did before it.
fn question(
    app: &App,
    main: &Main,
    dark: bool,
    snapshot: &Snapshot,
    picked: &Row,
    ask: &Arc<talia_native_client::workflows::Question>,
) -> El {
    let look = app.look(dark);
    let asked = list::asked(ask);
    let links = linked(look, main, ask);
    let evidence = main.workflow_detail().map(|detail| {
        let lines = detail
            .steps
            .iter()
            .filter(|step| step.kind != talia_native_client::workflows::StepKind::Ask)
            .map(|step| {
                let came = step.said.clone().unwrap_or_else(|| {
                    let lines = list::result_lines(&step.result);
                    let lines = lines.into_iter().map(|(label, value)| match label {
                        Some(label) => format!("{label}: {value}"),
                        None => value,
                    });
                    lines.collect::<Vec<_>>().join(", ")
                });
                let came = if came.is_empty() {
                    run::status_word(step.status).to_owned()
                } else {
                    came
                };
                row()
                    .gap(8.0)
                    .child(
                        text(step.name.clone())
                            .font(TINY_MEDIUM)
                            .color(look.text)
                            .truncate()
                            .w(96.0),
                    )
                    .child(
                        text(came)
                            .font(TINY)
                            .color(look.muted)
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    )
            })
            .collect::<Vec<_>>();
        (!lines.is_empty()).then(|| {
            col()
                .key("workflow-evidence")
                .pt(12.0)
                .gap(4.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                .child(text("What the run did").font(TINY).color(look.muted))
                .children(lines)
        })
    });
    col()
        .key("workflow-question")
        .px(20.0)
        .py(16.0)
        .gap(8.0)
        .child(question_title(app, look, snapshot, picked, ask))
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
                .map(|body| prose(look, "workflow-question-body".to_owned(), body)),
        )
        .children(links)
        .children(evidence.flatten())
        .child(asks::preview(look, main, ask, &asked))
}
