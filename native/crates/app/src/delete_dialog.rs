//! What is asked before a thread and its worktree are removed. Leaving a question, by Escape or
//! its first button, is a no; a press beside the card does nothing (`ConfirmDialogHost.tsx`).
//! No button answers until a double click would be over: the second press of one that opened a
//! question, or answered the one before, must not answer this one.

use std::sync::Arc;

use rune::{El, Tx};
use talia_native_client::threads::delete;
use talia_native_client::tidy;
use talia_native_parts::button::Variant;
use talia_native_parts::dialog::{Act, Question as Card};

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
            several: None,
        },
    }
}

/// A press of one of its buttons, once a double click would be over.
fn answer(
    server: Arc<str>,
    press: impl Fn(&mut App) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    keys::meant(move |app: &mut App, tx: &mut Tx| {
        let (clock, double) = (tx.clock(), tx.double_click_interval());
        let answers = |main: &mut Main| main.takes_an_answer(clock, double);
        if app.server_mut(&server).is_some_and(answers) {
            press(app);
        }
    })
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
    let question = question(main, asking);
    let (no, confirm, several) = (question.no, question.confirm, question.several);
    let keep = answer(Arc::clone(&server), {
        let server = Arc::clone(&server);
        move |app| {
            if let Some(main) = app.server_mut(&server) {
                no(main);
            }
        }
    });
    let yes = answer(Arc::clone(&server), {
        let server = Arc::clone(&server);
        move |app| {
            if let Some(several) = several {
                several(app, &server);
            } else if let Some(main) = app.server_mut(&server) {
                confirm(main);
            }
        }
    });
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
        ("delete-cancel", question.keep, keep),
    );
    layer.push(
        card.words(question.said)
            .act(Act::new("delete-confirm", question.yes, yes).variant(question.variant))
            .shown(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.server_mut(&mounted) {
                    main.question_shown(tx.clock());
                }
            })
            .build(app.look(dark).paint()),
    );
}
