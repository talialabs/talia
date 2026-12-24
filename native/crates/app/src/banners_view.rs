//! The lines over the message field that offer something to do (the web app's banner stack and the
//! notices at the end of its timeline): a usage limit, a changed branch, the goal, and a Stop.

use rune::{El, Icon, Tx, col, el, icon, row, text};
use talia_native_client::background::elapsed;
use talia_native_client::time::Millis;
use talia_native_client::turns::banners::{CLEAR_GOAL, RESUME_GOAL};

use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::opened::opened_in_pane;

pub fn lines(look: &Look, main: &Main, now: Millis) -> Vec<El> {
    let lines = [
        limit(look, main, now),
        branch(look, main),
        goal(look, main),
        stop(look, main, now),
        fresh(look, main),
    ];
    lines.into_iter().flatten().collect()
}

/// One line: what it is about, more of it, and what can be done.
fn line(look: &Look, key: &str, sign: &'static Icon, title: &str, more: &str, ends: Vec<El>) -> El {
    let words = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .items_center()
        .child(
            text(title)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            text(more)
                .font(SMALL)
                .color(look.muted)
                .min_w(0.0)
                .grow(1.0)
                .truncate()
                .help(more),
        );
    col().key(key).role("group").label(title).child(
        row()
            .h(32.0)
            .pl(13.0)
            .pr(8.0)
            .gap(8.0)
            .items_center()
            .child(icon(sign, 14.0).color(look.muted))
            .child(words)
            .children(ends),
    )
}

fn button(look: &Look, key: &str, words: &str, on: bool, press: fn(&mut Main, Millis)) -> El {
    let button = row()
        .key(key)
        .h(24.0)
        .px(8.0)
        .radius(8.0)
        .items_center()
        .role("button")
        .focusable(true)
        .label(words)
        .child(text(words).font(TINY_MEDIUM).color(look.muted));
    if on {
        button
            .hover_fill(look.hover)
            .on_press(crate::keys::meant(move |app, _| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    press(main, now);
                }
            }))
    } else {
        button.aria_disabled(true).opacity(0.5)
    }
}

/// "Copy request for admin": the words go to the clipboard, and a notice says what to do with them.
fn copy_request(look: &Look, words: &'static str) -> El {
    let label = "Copy request for admin";
    row()
        .key("limit-admin")
        .h(24.0)
        .px(8.0)
        .radius(8.0)
        .items_center()
        .role("button")
        .focusable(true)
        .label(label)
        .hover_fill(look.hover)
        .child(text(label).font(TINY_MEDIUM).color(look.muted))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            tx.copy(words.to_owned());
            if let Some(main) = app.main_mut() {
                let notice = Notice::success("Request copied");
                main.notify(notice.text("Send it to your workspace admin."));
            }
        })
}

fn dismiss(look: &Look, key: &str, name: &str, press: fn(&mut Main, Millis)) -> El {
    el().key(key)
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(name)
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 13.0).color(look.muted))
        .on_press(move |app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                press(main, now);
            }
        })
}

/// What `/clear` has armed, and the way back.
fn fresh(look: &Look, main: &Main) -> Option<El> {
    if !main.fresh_armed() {
        return None;
    }
    let keep = dismiss(look, "fresh-keep", "Keep the current session", |main, _| {
        main.disarm_fresh();
    });
    Some(line(
        look,
        "fresh-session",
        &icons::ERASER,
        "Your next message starts a fresh session",
        "The agent won't see earlier messages in this thread.",
        vec![keep],
    ))
}

fn limit(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let limit = main.limit_line(now)?;
    let saving = main.limit_saving();
    let snooze = limit.snooze.as_ref().map(|choice| {
        let on = !saving && !choice.disabled;
        button(look, "limit-snooze", choice.label, on, |main, now| {
            main.change_limit(false, now);
        })
    });
    let resume = limit.resume.as_ref().map(|choice| {
        let on = !saving && !choice.disabled;
        button(look, "limit-resume", choice.label, on, |main, now| {
            main.change_limit(true, now);
        })
    });
    let away = dismiss(
        look,
        "dismiss-limit",
        "Dismiss usage limit notice",
        Main::dismiss_limit,
    );
    let admin = limit.request.map(|words| copy_request(look, words));
    let ends = (snooze.into_iter().chain(resume))
        .chain(admin)
        .chain([away])
        .collect();
    let sign = if limit.title.starts_with("Resumes") {
        &icons::TIMER
    } else {
        &icons::GAUGE
    };
    Some(limit_strip(look, sign, &limit.title, &limit.detail, ends))
}

/// The one place that says a usage limit, in the colour of a warning. Where it is too narrow for
/// the reset time and the buttons, the buttons take a line of their own, as in the web app.
fn limit_strip(look: &Look, sign: &'static Icon, title: &str, more: &str, ends: Vec<El>) -> El {
    let words = row()
        // It takes what is free but for a sliver, so that the buttons stand at the end.
        .grow(1000.0)
        .min_w(240.0)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 14.0).color(look.waiting))
        .child(text(title).font(SMALL_MEDIUM).color(look.waiting))
        .child(
            text(more)
                .font(SMALL)
                .color(look.muted)
                .min_w(0.0)
                .truncate()
                .help(more),
        );
    let ends = row()
        .grow(1.0)
        .justify_end()
        .gap(8.0)
        .items_center()
        .children(ends);
    col().key("limit-line").role("group").label(title).child(
        row()
            .min_h(32.0)
            // Room above the words once the buttons stand under them.
            .py(4.0)
            .pl(13.0)
            .pr(8.0)
            .gap(8.0)
            .items_center()
            .flex_wrap()
            .child(words)
            .child(ends),
    )
}

fn branch(look: &Look, main: &Main) -> Option<El> {
    let branches = main.branch_changed()?;
    if branches.confirm {
        let title = format!("Switch to {}?", branches.thread);
        let more = "You have uncommitted changes. They'll carry over to the other branch, or \
                    block the switch if they conflict.";
        let cancel = button(look, "cancel-switch", "Cancel", true, |main, _| {
            main.keep_branch();
        });
        // "Switch branch" comes up where "Restore branch" was pressed: the pointer answers it
        // once a double click would be over. A key is at "Cancel".
        let switch = button(look, "confirm-switch", "Switch branch", true, |_, _| {})
            .on_mount(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.switch_question_shown(tx.clock());
                }
            })
            .on_press(|app: &mut App, tx: &mut Tx| {
                let (clock, double) = (tx.clock(), tx.double_click_interval());
                let keys = tx.by_keys();
                if let Some(main) = app.main_mut()
                    && (keys || main.takes_switch_answer(clock, double))
                {
                    main.restore_branch(true);
                }
            })
            .press_on_return();
        let ends = vec![
            opened_in_pane(cancel.press_on_return(), "cancel-switch"),
            switch,
        ];
        return Some(line(
            look,
            "branch-line",
            &icons::BRANCH,
            &title,
            more,
            ends,
        ));
    }
    let more = format!(
        "This thread last ran on {}. Sending will continue on {}.",
        branches.thread, branches.checked_out
    );
    let ends = vec![
        button(look, "restore-branch", "Restore branch", true, |main, _| {
            main.restore_branch(false);
        }),
        dismiss(
            look,
            "dismiss-branch",
            "Dismiss branch change notice",
            |main, _| main.dismiss_branch(),
        ),
    ];
    Some(line(
        look,
        "branch-line",
        &icons::BRANCH,
        "Branch changed",
        &more,
        ends,
    ))
}

fn goal(look: &Look, main: &Main) -> Option<El> {
    let (goal, said) = main.goal()?;
    let title = match &said.usage {
        Some(usage) => format!("{} · {usage}", said.title),
        None => said.title.clone(),
    };
    let resume = said.resume.then(|| {
        button(look, "goal-resume", "Resume", true, |main, _| {
            main.goal_command(RESUME_GOAL);
        })
    });
    let clear = said.clear.then(|| {
        button(look, "goal-clear", "Clear", true, |main, _| {
            main.goal_command(CLEAR_GOAL);
        })
    });
    let ends = resume.into_iter().chain(clear).collect();
    let objective = goal.objective.lines().next().unwrap_or_default();
    Some(line(
        look,
        "goal-line",
        &icons::CIRCLE_DOT,
        &title,
        objective,
        ends,
    ))
}

fn stop(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let stop = main.pending_stop()?;
    let time = stop.requested.map(|since| {
        text(elapsed(now - since))
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
    });
    let mut ends: Vec<El> = time.into_iter().collect();
    let (sign, title, more) = if stop.unresponsive {
        (
            &icons::WARNING,
            "Agent not responding to Stop",
            "It may be short on memory. Force stop kills its processes.",
        )
    } else {
        (&icons::STOPPED, "Stopping", "")
    };
    if stop.unresponsive && main.can_force_stop() {
        let forcing = main.forcing_stop();
        let words = if forcing {
            "Force stopping..."
        } else {
            "Force stop"
        };
        ends.push(button(look, "force-stop", words, !forcing, |main, _| {
            main.force_stop();
        }));
    }
    Some(line(look, "stop-line", sign, title, more, ends))
}
