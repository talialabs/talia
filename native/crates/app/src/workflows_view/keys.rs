//! The keys of the runs page (`WorkflowInbox.tsx`): J and K move through the list, a number picks
//! a choice and Return sends it, R writes the reason, O shows the run, L what it links to, / narrows the list.

use std::sync::Arc;

use rune::{Key, KeyEvent, Tx};
use talia_native_client::workflows::Question;
use talia_native_client::workflows::list::{self, Choice};

use crate::app::pages::Page;
use crate::app::workflows::{Deciding, Scope};
use crate::app::{App, Main};
use crate::front::Front;
use crate::{keys, pane_view};

const REASON: &str = "workflow-reason";

/// The open question of the picked row, where it is on screen.
fn question(main: &Main) -> Option<Arc<Question>> {
    let hidden = main.workflows_narrow() && !main.workflows_detail_open();
    if hidden || main.kind_hides_all() {
        return None;
    }
    let question = main.picked_workflow_row()?.ask?;
    let open = !matches!(
        main.deciding(&question.key()),
        Deciding::Answered(_)
            | Deciding::Sending(_)
            | Deciding::Closed
            | Deciding::ClosedUnanswered
    );
    open.then_some(question)
}

/// The runs list is what a key is for: nothing lies over it.
fn listening(main: &Main) -> bool {
    main.page() == Some(Page::Workflows)
        && main.settings_page().is_none()
        && main.workflows_on()
        && !main.definitions_shown()
        && main.front.get() == Front::Nothing
}

pub(crate) fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt || mods.logo {
        return false;
    }
    // A choice is taken only once its question has stood a while.
    let Some(main) = super::asks::pressed(app).filter(|main| listening(main)) else {
        return false;
    };
    // A field keeps its keys; Escape gives the list its own back.
    if tx.text_focused() {
        let leave = event.key == Key::Escape;
        if leave {
            tx.blur();
        }
        return leave;
    }
    let free = tx.focused().is_none();
    let hidden = main.workflows_narrow() && !main.workflows_detail_open();
    match &event.key {
        Key::Enter if free && hidden => main.show_workflows_detail(true),
        Key::Up | Key::Down if free => main.step_workflow_row(event.key == Key::Down),
        // A Return that is still held from before answers nothing.
        Key::Enter if free && !tx.key_repeat() => {
            let Some(question) = question(main) else {
                return false;
            };
            keys::uncovered(tx, move |app, _| {
                if let Some(main) = app.main_mut() {
                    main.send_armed(&question);
                }
            });
        }
        Key::Escape => {
            let armed = question(main).is_some_and(|question| {
                matches!(
                    main.deciding(&question.key()),
                    Deciding::Armed(_) | Deciding::NeedsReason(_)
                )
            });
            if main.workflow_beside().is_some() {
                main.close_workflow_beside();
            } else if armed {
                main.disarm();
            } else if main.workflow_run_open() {
                main.show_workflow_run(false);
            } else if main.workflows_narrow() && main.workflows_detail_open() {
                main.show_workflows_detail(false);
            } else {
                return false;
            }
        }
        Key::Text(typed) => match typed.as_str() {
            "j" | "k" => main.step_workflow_row(typed == "j"),
            "/" => pane_view::focus(main, tx, "workflows-filter"),
            "l" => {
                if hidden {
                    return false;
                }
                main.toggle_first_workflow_link();
            }
            "r" => {
                let Some(question) = question(main) else {
                    return false;
                };
                main.add_reason(&question.key());
                pane_view::focus(main, tx, REASON);
            }
            "o" => {
                let asks = main
                    .picked_workflow_row()
                    .is_some_and(|row| row.ask.is_some());
                if !asks || main.workflows_scope() != Scope::NeedsYou {
                    return false;
                }
                let open = main.workflow_run_open();
                main.show_workflow_run(!open);
            }
            // In what is linked, a number is not meant for the question below it.
            _ if !free && main.workflow_beside().is_some() => return false,
            digit => return arm(main, digit, tx),
        },
        _ => return false,
    }
    true
}

/// A number picks a choice. Nothing is sent before Return.
fn arm(main: &mut Main, typed: &str, tx: &mut Tx) -> bool {
    let Some(number) = typed.parse::<usize>().ok().filter(|n| (1..=9).contains(n)) else {
        return false;
    };
    let Some(question) = question(main) else {
        return false;
    };
    let choice: Option<Choice> = list::asked(&question).choices.into_iter().nth(number - 1);
    let Some(choice) = choice else {
        return false;
    };
    keys::uncovered(tx, move |app, tx| {
        let Some(main) = app.main_mut() else { return };
        main.arm_choice(&question, &choice);
        if matches!(main.deciding(&question.key()), Deciding::NeedsReason(_)) {
            main.add_reason(&question.key());
            pane_view::focus(main, tx, REASON);
        } else {
            // A button that has the keyboard would take the Return for itself.
            tx.blur();
        }
    });
    true
}
