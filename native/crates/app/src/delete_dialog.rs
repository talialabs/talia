//! What is asked before a thread and its worktree are removed. Leaving a question, by Escape or
//! its first button, is a no; a press beside the card does nothing (`ConfirmDialogHost.tsx`).
//! The second press of a double click that opened a question, or answered the one before, does not
//! answer this one ([`keys::act`]). The question about the worktree comes when the server has said
//! who else uses it: whatever is pressed just then was meant for something else.

use std::sync::Arc;

use rune::{El, Tx};
use talia_native_client::threads::delete;
use talia_native_client::tidy;
use talia_native_parts::button::Variant;
use talia_native_parts::dialog::Question as Card;

use crate::app::threads::delete::{Asking, Step};
use crate::app::tidy as tidy_state;
use crate::app::{App, Main};
use crate::keys;

struct Question {
    key: &'static str,
    title: String,
    said: String,
    /// What says no. Of the worktree, not "Cancel": the thread is to go all the same.
    keep: &'static str,
    yes: &'static str,
    /// What that button and Escape do.
    no: fn(&mut Main),
    confirm: fn(&mut Main),
    variant: Variant,
    /// Whether it comes when servers have answered, and not at once by the press that asked.
    alone: bool,
    /// Where it is about several threads, whose servers' screens are reached from the app.
    several: Option<fn(&mut App, &str)>,
}

fn question(main: &Main, asking: &Asking) -> Question {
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
            let tasks = main.tasks_of_threads(&[&asking.row.id]);
            let tasks = tidy::tasks_go_too(&tasks).map(|line| format!("\n{line}"));
            Question {
                key: "delete-thread",
                title: "Delete thread?".to_owned(),
                said: format!(
                    "This deletes \"{}\" and its chat history{more}. You can't undo this.{}",
                    asking.row.title,
                    tasks.unwrap_or_default()
                ),
                keep: "Cancel",
                yes: "Delete thread",
                no: Main::keep_thread,
                confirm: Main::delete_confirmed,
                variant: Variant::DestructiveOutline,
                alone: false,
                several: None,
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
                title: "Delete the worktree too?".to_owned(),
                said: format!(
                    "{who}\n{}\nThe thread is deleted either way.",
                    delete::worktree_name(&asking.row.cwd)
                ),
                keep: "Keep worktree",
                yes: "Delete worktree",
                no: |main| main.answer_worktree(false),
                confirm: |main| main.answer_worktree(true),
                variant: Variant::DestructiveOutline,
                alone: true,
                several: None,
            }
        }
        Step::Several { count, whose } => {
            let (title, said, yes) = tidy::delete_question(*count);
            let said = match whose {
                Some(whose) => format!("{said}\n{whose}"),
                None => said.to_owned(),
            };
            Question {
                key: "delete-threads",
                title,
                said,
                keep: "Cancel",
                yes,
                no: Main::keep_thread,
                confirm: |_| {},
                variant: Variant::DestructiveOutline,
                alone: false,
                several: Some(tidy_state::delete_confirmed),
            }
        }
        Step::Unpin { count } => {
            let (title, said) = tidy::unpin_question(&asking.row.title, *count);
            Question {
                key: "unpin-thread",
                title,
                said: said.to_owned(),
                keep: "Cancel",
                yes: "Confirm",
                no: Main::keep_thread,
                confirm: Main::unpin_confirmed,
                variant: Variant::Default,
                alone: false,
                several: count.map(|_| tidy_state::unpin_confirmed as fn(&mut App, &str)),
            }
        }
        Step::Archive => Question {
            key: "archive-thread",
            title: format!("Archive thread \"{}\"?", asking.row.title),
            said: String::new(),
            keep: "Cancel",
            yes: "Confirm",
            no: Main::keep_thread,
            confirm: Main::archive_confirmed,
            variant: Variant::Default,
            alone: false,
            several: None,
        },
    }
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
    // Drawn anew for another server: a press meant for the one before is none on this one.
    let name = if server.as_ref() == app.shown_server() {
        "delete-question".to_owned()
    } else {
        format!("delete-question:{server}")
    };
    let left = Arc::clone(&server);
    let question = question(main, asking);
    let (no, confirm, several) = (question.no, question.confirm, question.several);
    let keep = keys::meant({
        let server = Arc::clone(&server);
        move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.server_mut(&server) {
                no(main);
            }
        }
    });
    let yes = move |app: &mut App, _: &mut Tx| {
        if let Some(several) = several {
            several(app, &server);
        } else if let Some(main) = app.server_mut(&server) {
            confirm(main);
        }
    };
    let close = move |app: &mut App| {
        if let Some(main) = app.server_mut(&left) {
            no(main);
        }
    };
    let card = Card::new(
        name,
        question.key,
        question.title,
        close,
        ("delete-cancel", question.keep),
    );
    layer.push(
        card.words(question.said)
            .declines(keep)
            .by_itself(question.alone)
            .act(keys::act("delete-confirm", question.yes, yes).variant(question.variant))
            .build(app.look(dark).paint()),
    );
}
