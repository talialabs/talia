//! What the commands do that have no function of their own elsewhere: the message field's other
//! send, its controls, the copy of a reference, the usage page's keys and the right panel's tabs.
//! Each answers false when there is nothing to do, so the key goes on to whoever else wants it.

use rune::Tx;
use talia_native_client::keyboard;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::time;

use crate::app::notices::Notice;
use crate::app::pages::Page;
use crate::app::right::Surface;
use crate::app::usage::Metric;
use crate::app::{Main, threads};
use crate::composer;
use crate::field::Menu;

/// Whether the message field holds something that can be sent as a new message.
fn sendable(main: &Main) -> bool {
    let written = !main.draft_words().trim().is_empty()
        || !main.pictures().is_empty()
        || !main.files().is_empty();
    // A question and the edit of a queued message are answered by Return alone.
    written && main.question().is_none() && main.editing_queued().is_none()
}

/// `composer.sendAlternate`: the other of queue and steer, while a turn runs.
pub(super) fn send_alternate(main: &mut Main, tx: &mut Tx) -> bool {
    if !main.is_running() || !sendable(main) {
        return false;
    }
    main.send_as(tx, main.follow_up_queues(true));
    true
}

/// `chat.newWithoutProject`.
pub(super) fn new_without_project(main: &mut Main, tx: &mut Tx) -> bool {
    main.new_thread_without_project();
    composer::focus(main, tx);
    true
}

/// `thread.stop`.
pub(super) fn stop(main: &mut Main) -> bool {
    let running = main.is_running() && main.new_draft().is_none();
    if running {
        main.stop();
    }
    running
}

/// `thread.steerQueuedMessage`: the first queued message is sent now.
pub(super) fn steer_queued(main: &mut Main) -> bool {
    let first = main
        .thread()
        .and_then(|thread| thread.queued.first())
        .map(|one| one.run.clone());
    first.map(|run| main.send_queued(&run)).is_some()
}

/// `thread.editQueuedMessage`: the last queued message goes back into the field, from its start.
pub(super) fn edit_queued(main: &mut Main) -> bool {
    if main.draft.range() != (0, 0) || main.edit_blocked().is_some() {
        return false;
    }
    let last = main.thread().and_then(|thread| {
        let one = thread.queued.iter().rev().find(|one| one.editable)?;
        Some(one.run.clone())
    });
    last.map(|run| main.edit_queued(&run)).is_some()
}

/// `modelPicker.toggle`.
pub(super) fn model_menu(main: &mut Main) -> bool {
    let there = main.selection().is_some();
    if there {
        main.open_menu(Menu::Model);
    }
    there
}

/// `composer.effort`: the list of the model's options.
pub(super) fn effort_menu(main: &mut Main) -> bool {
    let selection = main.selection();
    let model = selection.and_then(|selection| main.catalog().model(selection));
    let there = model.is_some_and(|model| !model.traits.is_empty());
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
    let there = main.branch().is_some() && main.selection().is_some();
    if there {
        main.open_menu(Menu::Branch);
    }
    there
}

/// `composer.workspace`: local folder or new worktree, for a new thread.
pub(super) fn workspace_menu(main: &mut Main) -> bool {
    let there = main
        .new_draft()
        .is_some_and(|draft| draft.stage == threads::Stage::Writing);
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
    if main.question().is_some() || main.editing_queued().is_some() {
        return false;
    }
    let step = main.selection().and_then(|selection| {
        let model = main.catalog().model(selection)?;
        let one = model.traits.iter().find(|one| !one.steps.is_empty())?;
        let value = talia_native_client::catalog::step(selection, one, down)?;
        Some((one.id.clone(), value))
    });
    step.map(|(id, value)| main.choose_option(&id, value))
        .is_some()
}

/// `usage.cost`, `usage.tokens` and `usage.limits`: on the usage page, outside its fields.
pub(super) fn usage_metric(main: &mut Main, tx: &mut Tx, metric: Metric) -> bool {
    let there = main.page() == Some(Page::Usage) && !tx.text_focused();
    if there {
        main.show_usage_metric(metric, main.shortcuts.now);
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

/// `preview.toggle`: the panel's browser is shown or put away.
pub(super) fn toggle_preview(main: &mut Main) -> bool {
    if matches!(main.surface(), Some(Surface::Browser(_))) {
        main.toggle_panel();
        return true;
    }
    if main.new_draft().is_some() || !main.browser_supported() {
        return false;
    }
    let tab = main
        .tabs_of_thread()
        .iter()
        .find(|tab| matches!(tab, Surface::Browser(_)))
        .cloned();
    match tab {
        Some(tab) => main.open_surface(tab),
        None => main.new_browser_tab(None),
    }
    true
}

/// `pullRequests.toggle`: the tab with the thread's linked pull requests.
pub(super) fn toggle_linked_pulls(main: &mut Main) -> bool {
    if matches!(main.surface(), Some(Surface::PullRequests)) {
        main.toggle_panel();
        return true;
    }
    let there = main.thread_row().is_some() && main.new_draft().is_none();
    if there {
        main.open_pulls();
    }
    there
}

/// `pullRequest.copyNumber`: of the pull request that is open, on its page or in the panel.
pub(super) fn copy_pull_number(main: &mut Main, tx: &mut Tx) -> bool {
    let number = if main.page() == Some(Page::Pulls) {
        main.pulls.chosen().map(|chosen| chosen.number)
    } else {
        match main.panel_tabs().and_then(|(_, shown)| shown) {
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
    // While the right panel is open the card has no place.
    let there = main.panel_tabs().is_none() && main.thread_row().is_some();
    if there {
        main.details_hidden = !main.details_hidden;
        main.sync_card();
    }
    there
}

/// `terminal.next` and `terminal.previous`: the thread's terminal tabs.
pub(super) fn step_terminal(main: &mut Main, tx: &mut Tx, back: bool) -> bool {
    let Some(thread) = main.thread_id() else {
        return false;
    };
    let ids = main.terminals_of(thread);
    let shown = main.held_terminal();
    let Some(to) = keyboard::adjacent(&ids, shown, back).map(str::to_owned) else {
        return false;
    };
    main.open_surface(Surface::Terminal(to));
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

/// `rightPanel.close`: the tab that is shown goes (`layoutCommands.ts`).
pub(super) fn close_panel_tab(main: &mut Main) -> bool {
    let shown =
        { main.held().map(|held| held.surface.id()) }.or_else(|| main.surface().map(Surface::id));
    if let Some(id) = &shown {
        main.close_surface(id);
    }
    shown.is_some()
}
