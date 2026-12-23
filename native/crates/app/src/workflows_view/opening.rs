//! The block that opens a workflow's own thread in place of its script (`WorkflowOpeningBlock`):
//! what was started, its phases and agents, and the script.

use rune::{El, col, el, icon, row, text};
use talia_native_client::time::duration;
use talia_native_client::workflows::feed;
use talia_native_client::workflows::tool::{Member, State, Workflow};

use super::{WORKFLOW, prose, small_button};
use crate::app::App;
use crate::app::workflows::Opening;
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::rows::Shown;

/// How many lines of a long script stay in sight.
const FOLDED: usize = 10;

pub(crate) fn block(shown: &Shown, item: &str, script: &str, opening: &Opening) -> El {
    let look = shown.look;
    let workflow = opening.workflow.as_deref();
    let title = workflow.map_or("Workflow", Workflow::label);
    let described = workflow.and_then(|workflow| workflow.title.clone());
    let head = row()
        .gap(8.0)
        .items_start()
        .child(icon(&WORKFLOW, 14.0).color(look.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("Workflow started").font(TINY).color(look.muted))
                .child(
                    text(title.to_owned())
                        .font(SMALL_MEDIUM)
                        .color(look.title)
                        .truncate(),
                )
                .children(described.map(|words| text(words).font(TINY).color(look.muted).wrap())),
        )
        .children(
            workflow
                .and_then(Workflow::tally)
                .map(|tally| text(tally).font(TINY).color(look.muted)),
        );
    let mut agents = Vec::new();
    if let Some(workflow) = workflow {
        for phase in &workflow.phases {
            let tally = format!("{}/{}", phase.settled(), phase.members.len());
            let lines = (phase.members.iter())
                .map(|one| member(look, one, shown.now))
                .collect::<Vec<_>>();
            agents.push(
                col()
                    .key(format!("opening-phase-{}", phase.index))
                    .role("group")
                    .label(format!("{} phase", phase.title))
                    .gap(1.0)
                    .child(
                        row()
                            .px(8.0)
                            .gap(8.0)
                            .child(
                                text(phase.title.clone())
                                    .font(TINY)
                                    .color(look.muted)
                                    .truncate()
                                    .min_w(0.0),
                            )
                            .child(text(tally).font(TINY).color(look.muted)),
                    )
                    .children(lines),
            );
        }
        if !workflow.unphased.is_empty() {
            let lines = (workflow.unphased.iter())
                .map(|one| member(look, one, shown.now))
                .collect::<Vec<_>>();
            agents.push(col().key("opening-unphased").gap(1.0).children(lines));
        }
    }
    col()
        .key("workflow-opening")
        .role("group")
        .label(format!("Workflow started: {title}"))
        .py(8.0)
        .gap(12.0)
        .child(head)
        .children(agents)
        .child(source(look, item, script, opening.full))
}

/// One agent: what it is called, what it is at or came to, and how long it took. Its thread opens
/// from here.
fn member(look: &Look, member: &Member, now: i64) -> El {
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
    let failed = member.state == State::Failed;
    let detail = member.detail.clone().map(|detail| {
        text(detail)
            .font(TINY)
            .color(if failed { look.failed } else { look.muted })
            .truncate()
    });
    let line = row()
        .key(format!("opening-agent-{}", member.index))
        .px(8.0)
        .py(4.0)
        .gap(8.0)
        .radius(6.0)
        .items_center()
        .help(member.state.word())
        .child(dot)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(member.label.clone())
                        .font(TINY)
                        .color(look.text)
                        .truncate(),
                )
                .children(detail),
        )
        .children(time.map(|time| text(time).font(TINY).color(look.muted)));
    let Some(child) = member.child_thread.clone() else {
        return line.label(member.label.clone());
    };
    line.role("button")
        .focusable(true)
        .label(format!("Open {}", member.label))
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_thread(&child);
            }
        })
}

/// The script as a block of code, the start of a long one until all of it is asked for.
fn source(look: &Look, item: &str, script: &str, full: bool) -> El {
    let script = script.trim_end();
    let folds = script.lines().count() > FOLDED;
    let part = if folds && !full {
        script.lines().take(FOLDED).collect::<Vec<_>>().join("\n")
    } else {
        script.to_owned()
    };
    // A fence longer than any run of backticks in the script.
    let run = (part.split(|one| one != '`').map(str::len).max()).unwrap_or(0);
    let fence = "`".repeat(run.max(2) + 1);
    let words = format!("{fence}javascript\n{part}\n{fence}");
    let more = folds.then(|| {
        let words = if full {
            "Show less"
        } else {
            "Show full script"
        };
        row().child(small_button(look, "opening-script", words, |main| {
            main.toggle_opening_script();
        }))
    });
    col()
        .key("opening-source")
        .gap(4.0)
        .child(prose(look, format!("opening-script-{item}"), &words))
        .children(more)
}
