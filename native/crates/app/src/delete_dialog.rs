//! What is asked before a thread and its worktree are removed. Leaving a question, by Escape or
//! its first button, is a no; a press beside the card does nothing (`ConfirmDialogHost.tsx`).
//! No button answers until a double click would be over: the second press of one that opened a
//! question, or answered the one before, must not answer this one.

use std::sync::Arc;

use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::threads::delete;

use crate::app::threads::delete::{Asking, Step};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};

struct Question {
    key: &'static str,
    title: &'static str,
    said: String,
    /// What says no. Of the worktree, not "Cancel": the thread is to go all the same.
    keep: &'static str,
    yes: &'static str,
    /// What that button and Escape do.
    no: fn(&mut Main),
    confirm: fn(&mut Main),
}

fn question(asking: &Asking) -> Question {
    match &asking.step {
        Step::Thread { also } => {
            // The server names only those that are not archived, and deletes them all.
            let more = match *also {
                None => {
                    ", and any side chats and subagent threads it has, archived ones too".into()
                }
                Some(0) => ", and any archived side chats and subagent threads it has".into(),
                Some(1) => {
                    ", and the one side chat or subagent thread it has, and any archived ones"
                        .into()
                }
                Some(count) => {
                    format!(
                        ", and its {count} side chats and subagent threads, and any archived ones"
                    )
                }
            };
            Question {
                key: "delete-thread",
                title: "Delete thread?",
                said: format!(
                    "This deletes \"{}\" and its chat history{more}. You can't undo this.",
                    asking.row.title
                ),
                keep: "Cancel",
                yes: "Delete thread",
                no: Main::keep_thread,
                confirm: Main::delete_confirmed,
            }
        }
        Step::Worktree { along } => {
            let who = if along.is_empty() {
                "This thread is the only one linked to this worktree:"
            } else {
                "No thread that stays is linked to this worktree:"
            };
            Question {
                key: "delete-worktree",
                title: "Delete the worktree too?",
                said: format!(
                    "{who}\n{}\nThe thread is deleted either way.",
                    delete::worktree_name(&asking.row.cwd)
                ),
                keep: "Keep worktree",
                yes: "Delete worktree",
                no: |main| main.answer_worktree(false),
                confirm: |main| main.answer_worktree(true),
            }
        }
    }
}

fn button(
    look: &Look,
    server: &Arc<str>,
    key: &str,
    label: &str,
    variant: ButtonVariant,
    press: fn(&mut Main),
) -> El {
    let server = Arc::clone(server);
    Button::new(label)
        .variant(variant)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let Some(main) = app.server_mut(&server) else {
                return;
            };
            if main.takes_an_answer(tx.clock(), tx.double_click_interval()) {
                press(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
        // As a button of a web page: Return presses the one that has the keyboard.
        .press_on_return()
}

pub fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    // The question is of the server whose thread it asks about, shown or not.
    let Some((server, main)) = app.screen_with(main, |screen| screen.asking_delete().is_some())
    else {
        return;
    };
    let Some(asking) = main.asking_delete() else {
        return;
    };
    // Drawn anew for another server, so that its own card is said to have come up.
    let name = if server.as_ref() == app.shown_server() {
        "delete-question".to_owned()
    } else {
        format!("delete-question:{server}")
    };
    let (mounted, left) = (Arc::clone(&server), Arc::clone(&server));
    let look = &app.look(dark);
    let question = question(asking);
    let no = question.no;
    let card = col()
        .key(question.key)
        .role("alertdialog")
        .label(question.title)
        .w(420.0)
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.server_mut(&mounted) {
                main.question_shown(tx.clock());
            }
        })
        .modal(false, move |app: &mut App| {
            if let Some(main) = app.server_mut(&left) {
                no(main);
            }
        })
        .child(text(question.title).font(TITLE).color(look.text).wrap())
        .child(
            text(question.said)
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                // It has the keyboard when the question opens, so that Return says no.
                .child(
                    button(
                        look,
                        &server,
                        "delete-cancel",
                        question.keep,
                        ButtonVariant::Neutral,
                        no,
                    )
                    .autofocus(),
                )
                .child(button(
                    look,
                    &server,
                    "delete-confirm",
                    question.yes,
                    ButtonVariant::Danger,
                    question.confirm,
                )),
        );
    layer.push(
        col()
            // Without a name it is drawn anew when something comes or goes before it.
            .key(name)
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}
