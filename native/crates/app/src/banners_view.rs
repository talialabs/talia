//! The lines over the message field that offer something to do (the web app's banner stack and the
//! notices at the end of its timeline): a usage limit, a changed branch, the goal, and a Stop.

use rune::{El, Icon, Tx, col, el, icon, row, text};
use talia_native_client::time::Millis;
use talia_native_client::turns::banners::{CLEAR_GOAL, RESUME_GOAL};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::feedback::Status;
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY_MEDIUM};
use crate::notices_over_view::Said;
use crate::pane_view;
use crate::pill_view::once_still;

/// The goal, which stands over the message field for as long as there is one.
pub fn lines(look: &Look, main: &Main) -> Option<El> {
    goal(look, main)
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
    let button = shaped(look, key, words, on);
    match on {
        true => button.on_press(once_still(acts(press))),
        false => button,
    }
}

/// The same in the message field, which does not move.
fn in_field(look: &Look, key: &str, words: &str, press: fn(&mut Main, Millis)) -> El {
    shaped(look, key, words, true).on_press(acts(press))
}

fn acts(press: fn(&mut Main, Millis)) -> impl Fn(&mut App, &mut Tx) + 'static {
    crate::keys::meant(move |app, _| {
        let now = app.time();
        if let Some(main) = app.main_mut() {
            press(main, now);
        }
    })
}

fn shaped(look: &Look, key: &str, words: &str, on: bool) -> El {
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
    match on {
        true => button.hover_fill(look.hover),
        false => button.aria_disabled(true).opacity(0.5),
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
        .help(name)
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 13.0).color(look.muted))
        .on_press(once_still(move |app: &mut App, _| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                press(main, now);
            }
        }))
}

/// What `/clear` has armed, and the way back.
pub(crate) fn fresh(look: &Look, main: &Main) -> Option<Said> {
    if !main.fresh_armed() {
        return None;
    }
    let keep = dismiss(look, "fresh-keep", "Keep the current session", |main, _| {
        main.disarm_fresh();
    });
    Some(Said {
        key: "fresh-session",
        sign: &icons::ERASER,
        ink: look.muted,
        title: "Your next message starts a fresh session".to_owned(),
        more: Some("The agent won't see earlier messages in this thread.".to_owned()),
        body: None,
        ends: vec![keep],
        alert: false,
        brief: false,
    })
}

/// What became of `/feedback` (`ComposerFeedback.tsx`).
pub(crate) fn feedback(look: &Look, main: &Main) -> Option<Said> {
    let one = main.feedback_notice()?;
    let away = || {
        dismiss(
            look,
            "dismiss-feedback",
            "Dismiss feedback notice",
            |main, _| main.dismiss_feedback(),
        )
    };
    let (ink, title, more, ends) = match &one.status {
        Status::Uploading => (
            look.muted,
            "Sending feedback to OpenAI...",
            None,
            Vec::new(),
        ),
        Status::Sent(id) => {
            let copied = id.clone();
            let copy = Button::new("Copy ID")
                .variant(Variant::Ghost)
                .size(Size::Xs)
                .build(look.paint())
                .key("feedback-copy")
                .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(copied.clone()));
            let more = Some(format!("Thread ID: {id}"));
            (
                look.muted,
                "Feedback sent to OpenAI",
                more,
                vec![copy, away()],
            )
        }
        Status::Unsure => (
            look.waiting,
            "Not known whether the feedback reached OpenAI",
            Some("No answer came. It may have been sent.".to_owned()),
            vec![away()],
        ),
        Status::Failed(why) => (
            look.waiting,
            "Could not send feedback to OpenAI",
            Some(why.clone()),
            vec![away()],
        ),
    };
    Some(Said {
        key: "feedback-line",
        sign: &icons::MESSAGE_SQUARE,
        ink,
        title: title.to_owned(),
        more,
        body: None,
        ends,
        alert: matches!(one.status, Status::Failed(_) | Status::Unsure),
        brief: false,
    })
}

pub(crate) fn limit(look: &Look, main: &Main, now: Millis) -> Option<Said> {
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
    Some(Said {
        key: "limit-line",
        sign,
        ink: look.waiting,
        title: limit.title,
        more: Some(limit.detail).filter(|detail| !detail.is_empty()),
        body: None,
        ends,
        alert: true,
        brief: false,
    })
}

pub(crate) fn branch(look: &Look, main: &Main) -> Option<Said> {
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
            .on_press(once_still(|app: &mut App, tx: &mut Tx| {
                let (clock, double) = (tx.clock(), tx.double_click_interval());
                let keys = tx.by_keys();
                if let Some(main) = app.main_mut()
                    && (keys || main.takes_switch_answer(clock, double))
                {
                    main.restore_branch(true);
                }
            }))
            .press_on_return();
        let ends = vec![
            cancel
                .press_on_return()
                .on_mount(|app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut()
                        && main.switch_question_focuses()
                    {
                        pane_view::focus_now(main, tx, "cancel-switch", false);
                    }
                }),
            switch,
        ];
        return Some(Said {
            key: "branch-line",
            sign: &icons::BRANCH,
            ink: look.waiting,
            title,
            more: Some(more.to_owned()),
            body: None,
            ends,
            alert: true,
            brief: false,
        });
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
    Some(Said {
        key: "branch-line",
        sign: &icons::BRANCH,
        ink: look.waiting,
        title: "Branch changed".to_owned(),
        more: Some(more),
        body: None,
        ends,
        alert: true,
        brief: false,
    })
}

fn goal(look: &Look, main: &Main) -> Option<El> {
    let (goal, said) = main.goal()?;
    let title = match &said.usage {
        Some(usage) => format!("{} · {usage}", said.title),
        None => said.title.clone(),
    };
    let resume = said.resume.then(|| {
        in_field(look, "goal-resume", "Resume", |main, _| {
            main.goal_command(RESUME_GOAL);
        })
    });
    let clear = said.clear.then(|| {
        in_field(look, "goal-clear", "Clear", |main, _| {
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

pub(crate) fn stop(look: &Look, main: &Main) -> Option<Said> {
    let stop = main.pending_stop()?;
    let mut ends = Vec::new();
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
    Some(Said {
        key: "stop-line",
        sign,
        ink: if stop.unresponsive {
            look.waiting
        } else {
            look.muted
        },
        title: title.to_owned(),
        more: Some(more.to_owned()).filter(|more| !more.is_empty()),
        body: None,
        ends,
        alert: stop.unresponsive,
        brief: false,
    })
}
