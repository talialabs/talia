//! The line of the agent's task list in the pill over the message field: "Tasks", the step under way
//! and a count (refurnish's `ComposerActivityPill`). Pressed, it lists the steps.

use rune::{El, ScrollSpec, col, el, icon, row, text};
use talia_native_client::details_card::tasks::{Progress, Step};

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, TINY};

/// A list longer than this scrolls, so the message field stays on the screen.
const TALLEST: f32 = 320.0;

pub fn view(look: &Look, main: &Main) -> Option<El> {
    let line = main.task_line()?;
    let steps = &line.steps;
    let count = steps.len();
    let done = counted(steps, Progress::Completed);
    let all = done == count;
    let open = main.task_line_is_open(&line.plan);
    let sub = if all {
        Some("All completed")
    } else if open {
        None
    } else {
        let running = steps.iter().find(|step| step.status == Progress::Running);
        running.map(|step| step.text.as_str())
    };
    let name = sub.map_or_else(|| "Tasks".to_owned(), |sub| format!("Tasks: {sub}"));
    let name = format!("{name}, {done} of {count} completed");
    let (sign, ink) = if all {
        (&icons::CIRCLE_CHECK, look.done)
    } else {
        (&icons::LIST_CHECKS, look.muted)
    };
    let chevron = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON_UP
    };
    let plan = line.plan.clone();
    let head =
        row()
            .key("task-list-head")
            .role("button")
            .focusable(true)
            // As a web button: Return presses it, as Space does.
            .press_on_return()
            .label(name)
            .expanded(open)
            .h(28.0)
            .pl(9.0)
            .pr(5.0)
            .gap(6.0)
            .items_center()
            .radius(8.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_task_line(&plan);
                }
            })
            .child(
                el().size(14.0, 14.0)
                    .center()
                    .child(icon(sign, 14.0).color(ink)),
            )
            .child(text("Tasks").font(TINY).color(look.muted))
            .child(row().grow(1.0).flex_basis(0.0).min_w(0.0).children(
                sub.map(|sub| text(sub).font(TINY).color(look.faint).min_w(0.0).truncate()),
            ))
            .child(
                row().pr(4.0).child(
                    text(format!("{done}/{count}"))
                        .font(TINY)
                        .color(look.faint)
                        .font_features([(*b"tnum", 1)]),
                ),
            )
            .child(row().pr(6.0).child(icon(chevron, 12.0).color(look.muted)));
    let list = open.then(|| {
        col()
            .key("task-list-steps")
            .role("list")
            .label("Tasks")
            .max_h(TALLEST)
            .scroll(ScrollSpec::default())
            .pl(9.0)
            .pr(13.0)
            .pb(8.0)
            .gap(8.0)
            .children(
                steps
                    .iter()
                    .enumerate()
                    .map(|(at, step)| item(look, at, step)),
            )
    });
    Some(
        col()
            .key("task-list")
            .px(4.0)
            .pt(4.0)
            .gap(4.0)
            .child(head)
            .children(list),
    )
}

fn counted(steps: &[Step], status: Progress) -> usize {
    steps.iter().filter(|step| step.status == status).count()
}

fn item(look: &Look, at: usize, step: &Step) -> El {
    let (sign, sign_ink, ink) = match step.status {
        Progress::Completed => (&icons::CIRCLE_CHECK, look.done, look.muted),
        Progress::Running => (&icons::CIRCLE, look.link, look.text),
        Progress::Pending => (&icons::CIRCLE, look.faint, look.faint),
    };
    let after = match step.status {
        Progress::Running => Some("now".to_owned()),
        _ => step
            .duration_ms
            .map(|took| format!("{}s", took.saturating_add(500) / 1000)),
    };
    let name = format!("{}: {}", step.status.label(), step.text);
    let name = match (&after, step.status) {
        (Some(after), Progress::Completed | Progress::Pending) => format!("{name}, {after}"),
        _ => name,
    };
    // Some providers give a step no id: its place tells it from the others.
    let key = if step.id.is_empty() {
        format!("step-at:{at}")
    } else {
        format!("step:{}", step.id)
    };
    row()
        .key(key)
        .role("listitem")
        .label(name)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 12.0).color(sign_ink))
        .child(
            text(step.text.clone())
                .font(TINY)
                .color(ink)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(after.map(|after| {
            text(after)
                .font(TINY)
                .color(look.faint)
                .font_features([(*b"tnum", 1)])
        }))
}
