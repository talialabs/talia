//! What is asked before a thread and its worktree are removed. Leaving a question, by Escape or
//! Cancel, is a no; a press beside the card does nothing (`ConfirmDialogHost.tsx`).

use rune::{Color, El, col, el, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::threads::delete;

use crate::app::threads::delete::Step;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};

struct Question {
    key: &'static str,
    title: &'static str,
    said: String,
    yes: &'static str,
    /// What Cancel and Escape do.
    no: fn(&mut Main),
    confirm: fn(&mut Main),
}

fn question(step: &Step) -> Question {
    match step {
        Step::Thread { title } => Question {
            key: "delete-thread",
            title: "Delete thread?",
            said: format!("This deletes \"{title}\" and its chat history. You can't undo this."),
            yes: "Delete thread",
            no: Main::keep_thread,
            confirm: Main::delete_confirmed,
        },
        Step::Worktree { path, .. } => Question {
            key: "delete-worktree",
            title: "Delete the worktree too?",
            said: format!(
                "This thread is the only one linked to this worktree:\n{}",
                delete::worktree_name(path)
            ),
            yes: "Delete worktree",
            no: |main| main.answer_worktree(false),
            confirm: |main| main.answer_worktree(true),
        },
    }
}

fn button(look: &Look, key: &str, label: &str, variant: ButtonVariant, press: fn(&mut Main)) -> El {
    Button::new(label)
        .variant(variant)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
        // As a button of a web page: Return presses the one that has the keyboard.
        .press_on_return()
}

pub fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(asking) = main.asking_delete() else {
        return;
    };
    let look = &app.look(dark);
    let question = question(&asking.step);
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
        .modal(false, move |app: &mut App| {
            if let Some(main) = app.main_mut() {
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
                    button(look, "delete-cancel", "Cancel", ButtonVariant::Neutral, no).autofocus(),
                )
                .child(button(
                    look,
                    "delete-confirm",
                    question.yes,
                    ButtonVariant::Danger,
                    question.confirm,
                )),
        );
    layer.push(
        col()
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
