//! The lines of a worktree's setup, under the message that started it (`WorktreeSetupCard.tsx`).

use std::collections::HashSet;

use rune::{El, Icon, TextStyle, Tx, col, icon, row, text};
use talia_native_client::threads::setup::{Line, Phase, Setup, Status};
use talia_native_client::time::{Millis, duration, working};
use talia_native_parts::values;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::rows;

const OUTPUT: TextStyle = TextStyle::new(12.5, 400.0).mono().lh(17.5);

pub fn view(look: &Look, setup: &Setup, open: &HashSet<String>, now: Millis) -> El {
    let lines = setup.lines(open.contains("summary"));
    let lines = lines.iter().map(|line| {
        let opened = open.contains(&line.id);
        let body = line.body.as_ref().filter(|_| opened).map(|body| {
            col()
                .key("output")
                .ml(24.0)
                .mt(4.0)
                .mb(8.0)
                .px(10.0)
                .py(8.0)
                .radius(values::CONTROL)
                .fill(look.code)
                .child(text(body.clone()).font(OUTPUT).color(look.text).wrap())
        });
        col()
            .key(format!("setup:{}", line.id))
            .child(head(look, setup, line, opened, now))
            .children(body)
    });
    let cancel = setup.cancellable().then(|| {
        row().key("setup-foot").child(
            row()
                .key("setup-cancel")
                .role("button")
                .focusable(true)
                .label("Cancel")
                .h(24.0)
                .px(6.0)
                .gap(6.0)
                .items_center()
                .radius(6.0)
                .hover_fill(look.hover)
                .child(icon(&icons::CLOSE, 12.0).color(look.muted))
                .child(text("Cancel").font(TINY).color(look.muted))
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.cancel_setup();
                    }
                }),
        )
    });
    col()
        .key("setup")
        .role("group")
        .label("Worktree setup")
        .gap(4.0)
        .pt(4.0)
        .pb(12.0)
        .children(lines)
        .children(cancel)
}

fn sign(line: &Line) -> &'static Icon {
    match line.id.as_str() {
        "check-project" | "summary" | "failure" => &icons::FOLDER,
        "fetch" | "checkout" => &icons::BRANCH,
        "submodules" => &icons::FILE,
        "setup-script" => &icons::TERMINAL,
        _ => &icons::BRAIN,
    }
}

fn head(look: &Look, setup: &Setup, line: &Line, opened: bool, now: Millis) -> El {
    let running = line.status == Status::Running && setup.phase == Phase::Running;
    let ink = match line.status {
        Status::Failed => look.failed,
        Status::Warning => look.waiting,
        _ if running => look.text,
        _ => look.muted,
    };
    let time = line.started.and_then(|started| match line.ended {
        _ if running => Some(working(now - started)),
        Some(ended) => Some(duration((ended - started).max(0))),
        None => None,
    });
    let percent = line
        .percent
        .filter(|_| running)
        .map(|percent| format!("{percent}%"));
    let aside = |words: String| text(words).font(TINY).color(look.faint);
    let failed = line.status == Status::Failed;
    let head = row()
        .key("work")
        .h(24.0)
        .gap(10.0)
        .items_center()
        .radius(6.0)
        .child(icon(sign(line), 14.0).color(ink))
        .child(
            text(line.words.clone())
                .font(SMALL)
                .color(if running { look.text } else { look.muted })
                .min_w(0.0)
                .truncate(),
        )
        .child(row().grow(1.0))
        .children(percent.map(aside))
        .children(time.map(aside))
        .children(failed.then(|| icon(&icons::CLOSE, 12.0).color(look.failed)));
    // A summary opens to the other lines; another line to what came of it.
    if line.body.is_none() && line.id != "summary" {
        return head.role("status").label(line.words.clone());
    }
    let label = if failed {
        format!("{}, setup step failed", line.words)
    } else {
        line.words.clone()
    };
    let id = line.id.clone();
    head.role("button")
        .focusable(true)
        .label(label)
        .expanded(opened)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            rows::hold(app, tx);
            if let Some(main) = app.main_mut() {
                Main::toggle_setup(main, &id);
            }
        })
}
