//! What the commands do that have no function of their own elsewhere: the message field's ways of
//! sending, its controls, the copy of a reference, the usage page's keys and the right panel's tabs.
//! Each answers false when there is nothing to do, so the key goes on to whoever else wants it.

use rune::Tx;
use talia_native_client::browser::Input;
use talia_native_client::keyboard;
use talia_native_client::threads::actions;

use crate::app::browser::ADDRESS;
use crate::app::notices::Notice;
use crate::app::pages::Page;
use crate::app::right::Surface;
use crate::app::usage::Metric;
use crate::app::{Main, threads};
use crate::field::Menu;
use crate::{composer, terminal_view};

/// Whether the message field holds something that can be sent as a new message.
fn sendable(main: &Main) -> bool {
    let written = !main.draft_words().trim().is_empty()
        || !main.pictures().is_empty()
        || !main.files().is_empty();
    // A question and the edit of a queued message are answered by Return alone.
    written && main.question().is_none() && main.editing_queued().is_none()
}

/// Sends what is written; false when it stayed in the field.
fn sent(main: &mut Main, tx: &mut Tx, queue: bool) -> bool {
    if !sendable(main) {
        return false;
    }
    main.send_as(tx, queue);
    main.draft_words().trim().is_empty() && main.pictures().is_empty()
}

/// `composer.sendAlternate`: the other of queue and steer, while a turn runs.
pub(super) fn send_alternate(main: &mut Main, tx: &mut Tx) -> bool {
    if !main.is_running() || !sendable(main) {
        return false;
    }
    main.send_as(tx, main.follow_up_queues(true));
    true
}

/// The project of the open thread, for a new thread beside it.
fn project(main: &Main) -> Option<String> {
    main.thread_row().map(|row| row.project_id.clone())
}

/// `composer.sendBackground`: a new thread starts and the next one is written at once.
pub(super) fn send_in_background(main: &mut Main, tx: &mut Tx) -> bool {
    let Some(id) = main.new_draft().map(|draft| draft.row.id.clone()) else {
        return false;
    };
    let Some(project) = project(main).filter(|_| sendable(main)) else {
        return false;
    };
    main.launch(tx);
    // What it could not start stays in the field, with the reason under it.
    let kept = main.new_draft();
    if kept.is_some_and(|draft| draft.stage == threads::Stage::Writing) {
        return true;
    }
    main.shortcuts.background.insert(id);
    main.new_thread_in(&project);
    composer::focus(tx);
    true
}

/// `composer.sendAndNewThread`: in a thread, sends and begins a new one.
pub(super) fn send_and_new(main: &mut Main, tx: &mut Tx) -> bool {
    if main.new_draft().is_some() {
        return false;
    }
    let Some(project) = project(main) else {
        return false;
    };
    if !sent(main, tx, main.follow_up_queues(false)) {
        return false;
    }
    main.new_thread_in(&project);
    composer::focus(tx);
    true
}

/// `composer.sendAndNextThread`: sends and goes to the thread under this one, or to a new one.
pub(super) fn send_and_next(main: &mut Main, tx: &mut Tx) -> bool {
    if main.new_draft().is_some() {
        return false;
    }
    let order = main.listed_order();
    let next = main.thread_id().and_then(|id| {
        let at = order.iter().position(|one| one == id)?;
        order.get(at + 1).cloned()
    });
    let project = project(main);
    if !sent(main, tx, main.follow_up_queues(false)) {
        return false;
    }
    match (next, project) {
        (Some(next), _) => main.open_thread(&next),
        (None, Some(project)) => main.new_thread_in(&project),
        (None, None) => {}
    }
    composer::focus(tx);
    true
}

/// `chat.newWithoutProject`.
pub(super) fn new_without_project(main: &mut Main, tx: &mut Tx) -> bool {
    // The new thread begins in a project and moves to the folder for threads without one.
    if main.view.shell.projects.is_empty() {
        return false;
    }
    main.new_thread();
    main.start_without_project();
    composer::focus(tx);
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

/// `thread.copyReference`: what the shown tab of the right panel is about, else the thread's pull
/// request, else the thread (`resolveActiveReferenceCopyTarget`).
pub(super) fn copy_reference(main: &mut Main, tx: &mut Tx) -> bool {
    let Some((value, done)) = reference(main) else {
        return false;
    };
    tx.copy(value.clone());
    main.notify(Notice::success(done).text(value));
    true
}

fn reference(main: &Main) -> Option<(String, &'static str)> {
    let surface = main.panel_tabs().and_then(|(_, shown)| shown);
    let root = main.thread_row().map(|row| row.cwd.clone());
    let root = root.filter(|root| !root.is_empty());
    match surface {
        Some(Surface::Browser(tab)) => {
            let url = main.browser_tab(tab).map(|tab| tab.url.trim().to_owned());
            if let Some(url) = url.filter(|url| !url.is_empty()) {
                return Some((url, "Browser URL copied"));
            }
        }
        Some(Surface::PullRequest {
            repository, number, ..
        }) => {
            // While it is not known, neither another pull request nor the thread is copied.
            let row = main.thread_row()?;
            let link = row
                .pulls
                .iter()
                .find(|link| link.number == *number && &link.repository == repository)?;
            return Some((link.url.clone(), "PR link copied"));
        }
        Some(Surface::Issue { id, .. }) => {
            let url = main.issues.opened(id).map(|opened| opened.url.clone());
            return url
                .filter(|url| !url.is_empty())
                .map(|url| (url, "Issue link copied"));
        }
        Some(Surface::File(path)) => {
            let path = match &root {
                Some(root) if !path.starts_with('/') => format!("{root}/{path}"),
                _ => path.clone(),
            };
            return Some((path, "File path copied"));
        }
        Some(Surface::Files) => {
            if let Some(root) = root {
                return Some((root, "Folder path copied"));
            }
        }
        Some(Surface::Side(side)) => return link(main, side),
        _ => {}
    }
    let row = main.thread_row()?;
    if let Some(pull) = &row.pull {
        return Some((pull.url.clone(), "PR link copied"));
    }
    main.new_draft().is_none().then(|| link(main, &row.id))?
}

fn link(main: &Main, thread: &str) -> Option<(String, &'static str)> {
    let origin = Some(&main.origin).filter(|origin| !origin.is_empty())?;
    let link = actions::thread_link(origin, &main.quotes.environment, thread);
    Some((link, "Thread copied"))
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

/// `modelPicker.jump.N`: the model with this number in the open list, counting from 1.
pub(super) fn jump_model(main: &mut Main, number: usize) -> bool {
    if main.menu() != Some(Menu::Model) {
        return false;
    }
    let mut models = main.catalog().providers.iter().flat_map(|provider| {
        let models = provider.models.iter();
        models.map(move |model| (&provider.instance, &model.slug))
    });
    let at = number.checked_sub(1).and_then(|at| models.nth(at));
    let Some((instance, slug)) = at.map(|(one, two)| (one.clone(), two.clone())) else {
        return false;
    };
    main.choose_model(&instance, &slug);
    true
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

/// `preview.refresh`.
pub(super) fn refresh_preview(main: &mut Main) -> bool {
    let there = matches!(main.surface(), Some(Surface::Browser(_)));
    if there {
        main.tell_browser(&Input::Reload);
    }
    there
}

/// `preview.focusUrl`.
pub(super) fn focus_address(main: &mut Main, tx: &mut Tx) -> bool {
    let there = matches!(main.surface(), Some(Surface::Browser(_)));
    if there {
        tx.focus(ADDRESS, true);
    }
    there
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
    }
    there
}

/// `terminal.next` and `terminal.previous`: the thread's terminal tabs.
pub(super) fn step_terminal(main: &mut Main, tx: &mut Tx, back: bool) -> bool {
    let ids: Vec<String> = main
        .tabs_of_thread()
        .iter()
        .filter_map(|tab| match tab {
            Surface::Terminal(id) => Some(id.clone()),
            _ => None,
        })
        .collect();
    let shown = match main.surface() {
        Some(Surface::Terminal(id)) => Some(id.as_str()),
        _ => None,
    };
    let Some(to) = keyboard::adjacent(&ids, shown, back).map(str::to_owned) else {
        return false;
    };
    tx.focus(terminal_view::key(&to), false);
    main.open_surface(Surface::Terminal(to));
    true
}

impl Main {
    /// A thread sent in the background has started: it says so, and offers to go there.
    pub(crate) fn started_in_background(&mut self, thread: &str) {
        if !self.shortcuts.background.remove(thread) {
            return;
        }
        let id = thread.to_owned();
        let notice = Notice::success("Started in background");
        self.notify(notice.action("Open", move |main| main.open_thread(&id)));
    }

    /// A thread sent in the background did not start. True when this said so.
    pub(crate) fn refused_in_background(&mut self, thread: &str, reason: &str) -> bool {
        if !self.shortcuts.background.remove(thread) {
            return false;
        }
        let id = thread.to_owned();
        let notice = Notice::error("Background task failed").text(reason);
        self.notify(notice.action("Open draft", move |main| main.open_thread(&id)));
        true
    }
}
