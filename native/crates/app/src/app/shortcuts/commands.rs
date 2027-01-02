//! What the commands do that have no function of their own elsewhere: the message field's other
//! send, its controls, the copy of a reference and the usage page's keys.
//! Each answers false when there is nothing to do, so the key goes on to whoever else wants it.

use rune::Tx;
use talia_native_client::palette_rest::Target;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::time;
use talia_native_client::{effort_button, keyboard};

use crate::app::notices::Notice;
use crate::app::pages::Page;
use crate::app::right::Surface;
use crate::app::usage::Metric;
use crate::app::{Main, threads};
use crate::field::Menu;
use crate::{choose, composer};

/// Whether the message field holds something that can be sent as a new message.
fn sendable(main: &Main) -> bool {
    let written = !main.draft_words().trim().is_empty()
        || !main.pictures().is_empty()
        || !main.files().is_empty();
    // The edit of a queued message is saved by Return alone.
    written && main.editing_queued().is_none()
}

/// `composer.sendAlternate`: the other of queue and steer, while a turn runs or is about to.
pub(super) fn send_alternate(main: &mut Main, tx: &mut Tx) -> bool {
    if !main.turn_is_ahead() || !sendable(main) {
        return false;
    }
    main.send_as(tx, main.follow_up_queues(true));
    true
}

/// `thread.copyReference`, of what that is now.
pub(super) fn copy_reference(main: &mut Main, tx: &mut Tx, target: Option<Target>) -> bool {
    if let Some(target) = &target {
        tx.copy(target.value.clone());
        main.copied_reference(target.done, &target.value);
    }
    target.is_some()
}

/// `thread.stop`.
pub(super) fn stop(main: &mut Main) -> bool {
    let running = main.is_running() && main.new_draft().is_none();
    if running {
        main.stop(main.time_noted());
    }
    running
}

/// The list under a side chat's field that a command opens.
pub(super) fn side_menu(command: &str) -> Option<Menu> {
    match command {
        "modelPicker.toggle" => Some(Menu::Model),
        "composer.effort" => Some(Menu::Options),
        "composer.mode" => Some(Menu::Access),
        "composer.branch" => Some(Menu::Branch),
        _ => None,
    }
}

/// Opens or closes that list, where the line under the field has its button ([`choose::line`]).
pub(super) fn open_in_side(main: &mut Main, thread: &str, menu: Menu, tx: &mut Tx) -> bool {
    let there = main
        .view
        .shell
        .thread(thread)
        .is_some_and(|row| match menu {
            Menu::Options => main.catalog().has_options(&main.selection_of(row)),
            Menu::Model => !main.config_to_come(),
            Menu::Branch => !row.cwd.is_empty() && main.branch_of(row).is_some(),
            _ => true,
        });
    if there {
        main.open_menu_of(Some(thread), menu);
    }
    keyboard_in(there, main, tx)
}

/// Whether a command steps the effort, and then whether down.
pub(super) fn effort_goes_down(command: &str) -> Option<bool> {
    match command {
        "composer.decreaseEffort" => Some(true),
        "composer.increaseEffort" => Some(false),
        _ => None,
    }
}

/// The same in the field of the side chat `side`.
pub(super) fn send_alternate_in(main: &mut Main, side: &str) -> bool {
    let of = Some(side);
    let written = !main.words_in(of).trim().is_empty()
        || !main.pictures_for(side).is_empty()
        || !main.files_for(side).is_empty();
    // The field may hold an answer, or a queued message that is edited.
    let free = main.side_asked(side).is_none() && main.editing_queued_of(of).is_none();
    if !main.turn_is_ahead_of(of) || !written || !free {
        return false;
    }
    main.send_side_as(side, main.follow_up_queues_of(of, true));
    true
}

/// `thread.steerQueuedMessage`: the first message in the queue of the side chat `side`, or of the
/// open thread, is sent now. While that one is edited the key does nothing, and nobody else has it.
pub(super) fn steer_queued(main: &mut Main, side: Option<&str>) -> bool {
    let first = main.waiting_queue(side).first().map(|one| one.run.clone());
    let Some(open) = side.or_else(|| main.thread_id()) else {
        return false;
    };
    let Some(first) = first else {
        // One that is still on its way there keeps the key too.
        return main.sent_queued(open).next().is_some();
    };
    if !main.is_edited(open, &first) {
        main.send_queued(side, &first);
    }
    true
}

/// The last queued message that can be edited, where the field is free for it: while one is edited
/// the key moves the caret.
fn last_to_edit(main: &Main, side: Option<&str>) -> Option<String> {
    let caret = match side {
        Some(side) => main.side_chat(side)?.field.range(),
        None => main.draft.range(),
    };
    let busy = main.edit_blocked(side).is_some() || main.editing_queued_of(side).is_some();
    if caret != (0, 0) || busy {
        return None;
    }
    let queue = main.waiting_queue(side);
    let last = queue.iter().rev().find(|one| one.editable)?;
    Some(last.run.clone())
}

pub(super) fn can_edit_queued(main: &Main, side: Option<&str>) -> bool {
    last_to_edit(main, side).is_some()
}

/// `thread.editQueuedMessage`: the last queued message goes back into the field, from its start. Its
/// row is seen, also where the queue is long (`setShowAll` in `QueuedRunsControl.tsx`).
pub(super) fn edit_queued(main: &mut Main, side: Option<&str>) -> bool {
    let Some(last) = last_to_edit(main, side) else {
        return false;
    };
    if let Some(open) = side.or_else(|| main.thread_id()).map(str::to_owned) {
        main.turns.queue_all.insert(open);
    }
    main.edit_queued_of(side, &last);
    true
}

/// The keyboard goes into the list a shortcut opened, and back to the message field when it
/// closed one.
pub(super) fn keyboard_in(there: bool, main: &Main, tx: &mut Tx) -> bool {
    if there && main.menu().is_none() && main.threads.menu.is_none() {
        composer::focus(main, tx);
    } else if there {
        choose::focus_list(main, tx, true);
    }
    there
}

/// `modelPicker.toggle`.
pub(super) fn model_menu(main: &mut Main) -> bool {
    // Its button is not there yet, and the list would be empty.
    let there = main.selection().is_some() && !main.config_to_come();
    if there {
        main.open_menu(Menu::Model);
    }
    there
}

/// `composer.effort`: the list of the model's options.
pub(super) fn effort_menu(main: &mut Main) -> bool {
    let selection = main.selection();
    let there = selection.is_some_and(|selection| main.catalog().has_options(&selection));
    if there {
        main.open_menu(Menu::Options);
    }
    there
}

/// `composer.mode`.
pub(super) fn access_menu(main: &mut Main) -> bool {
    let there = main.access().is_some() && main.selection().is_some();
    if there {
        main.open_menu(Menu::Access);
    }
    there
}

/// `composer.branch`: where a new thread starts from, or the branches of an open one.
pub(super) fn branch_menu(main: &mut Main) -> bool {
    if let Some(draft) = main.new_draft() {
        let there = draft.stage == threads::Stage::Writing && draft.chooses_base();
        if there {
            main.open_draft_menu(threads::Menu::Base);
        }
        return there;
    }
    let waits = main.branch_waits().is_some();
    let there = !waits && main.branch().is_some() && main.selection().is_some();
    if there {
        main.open_menu(Menu::Branch);
    }
    there
}

/// `composer.workspace`: local folder or new worktree, for a new thread.
pub(super) fn workspace_menu(main: &mut Main) -> bool {
    let there = main.chooses_workspace();
    if there {
        main.open_draft_menu(threads::Menu::Mode);
    }
    there
}

/// `composer.previousWorktree`.
pub(super) fn previous_worktree(main: &mut Main) -> bool {
    let there = main.previous_worktree().is_some();
    if there {
        main.use_previous_worktree();
    }
    there
}

/// `composer.increaseEffort` and `decreaseEffort` (`getReasoningTraitStep`): the next level that
/// can be picked, going round.
pub(super) fn step_effort(main: &mut Main, down: bool) -> bool {
    main.editing_queued().is_none() && step_effort_of(main, None, down)
}

/// The same for the side chat `side`, or for the open thread.
pub(super) fn step_effort_of(main: &mut Main, side: Option<&str>, down: bool) -> bool {
    let step = main.field_row(side).and_then(|row| {
        let selection = main.selection_of(row);
        let model = main.catalog().shown(&selection).model?;
        let words = main.words_in(side);
        let (one, value) = effort_button::step(model, &selection, &words, down)?;
        Some((one.id.clone(), value))
    });
    step.map(|(id, value)| main.choose_option_of(side, &id, value))
        .is_some()
}

/// `usage.cost`, `usage.tokens` and, without a measure, `usage.limits`: on the usage page, outside
/// its fields. Each brings its part of the page to the top.
pub(super) fn usage_metric(main: &mut Main, tx: &mut Tx, metric: Option<Metric>) -> bool {
    let there = main.page() == Some(Page::Usage) && !tx.text_focused();
    if there {
        if let Some(metric) = metric {
            main.show_usage_metric(metric);
        }
        let part = metric.map_or(crate::usage_view::LIMITS, |_| crate::usage_view::SPEND);
        tx.scroll_key_to(part, 0.0);
    }
    there
}

/// `usage.period.*`.
pub(super) fn usage_days(main: &mut Main, days: u16) -> bool {
    let there = main.page() == Some(Page::Usage);
    if there {
        main.show_usage_days(days, main.shortcuts.now);
    }
    there
}

/// `pullRequest.copyNumber`: of the pull request that is open, on its page or beside its thread.
pub(super) fn copy_pull_number(main: &mut Main, tx: &mut Tx) -> bool {
    let number = if main.page() == Some(Page::Pulls) {
        main.pulls.chosen().map(|chosen| chosen.number)
    } else {
        match main.surface() {
            Some(Surface::PullRequest { number, .. }) => Some(*number),
            _ => None,
        }
    };
    let Some(number) = number else {
        return false;
    };
    let number = format!("#{number}");
    tx.copy(number.clone());
    main.notify(Notice::success("PR number copied").text(number));
    true
}

/// `threadPanel.toggle`: the details card beside the conversation.
pub(super) fn toggle_details(main: &mut Main) -> bool {
    main.toggle_card()
}

/// `terminal.next` and `terminal.previous`: the thread's terminal tabs.
pub(super) fn step_terminal(main: &mut Main, tx: &mut Tx, back: bool) -> bool {
    let Some(thread) = main.thread_id() else {
        return false;
    };
    let ids = main.terminals_to_step(thread);
    let shown = main.shown_terminal();
    let Some(to) = keyboard::adjacent(&ids, shown.as_deref(), back).map(str::to_owned) else {
        return false;
    };
    main.show_terminal(&to);
    composer::focus(main, tx);
    true
}

/// `thread.toggleRead`: a finished answer that was not seen counts as seen, and the other way.
pub(super) fn toggle_read(main: &mut Main) -> bool {
    let Some(row) = main.thread_id().and_then(|id| main.listed(id)) else {
        return false;
    };
    if !row.can_mark_unread || !row.can_archive {
        return false;
    }
    let marks = &row.marks;
    // No completion: a scheduled check that said nothing.
    let Some(completed) = marks.completed.as_deref().and_then(time::millis) else {
        return false;
    };
    let (id, updated) = (row.id.clone(), marks.updated.clone());
    let visited = marks.visited.as_deref().and_then(time::millis);
    if visited.is_some_and(|seen| seen < completed) {
        let at = match time::millis(&updated) {
            Some(at) if at > completed => updated,
            _ => marks.completed.clone().unwrap_or(updated),
        };
        main.mark_visited(&id, &at);
    } else {
        main.row_action(&id, RowAction::MarkUnread);
    }
    true
}

/// `thread.regenerateTitle`.
pub(super) fn regenerate_title(main: &mut Main) -> bool {
    let id = main.thread_id().filter(|id| main.listed(id).is_some());
    let Some(id) = id.map(str::to_owned) else {
        return false;
    };
    // Asked for already: nothing to add, and the key is taken.
    main.regenerate_title(&id);
    true
}

/// `rightPanel.close`: the surface that has the keyboard goes, else what is shown beside the
/// conversation that has it.
pub(super) fn close_panel_tab(main: &mut Main) -> bool {
    let thread = main.thread_id().map(str::to_owned);
    let beside = |main: &Main| {
        let held = main
            .held()
            .filter(|held| Some(&held.thread) == thread.as_ref())?;
        let terminal = main.held_terminal().is_some();
        (!terminal).then(|| held.surface.id())
    };
    let own = main.held().map(|held| held.surface.id());
    let shown = own.or_else(|| {
        let panes = main.panes().into_iter();
        let mut shown = panes.filter_map(|pane| main.with_pane(pane, beside).flatten());
        shown.next()
    });
    if let Some(id) = &shown {
        main.close_surface(id);
    }
    shown.is_some()
}
