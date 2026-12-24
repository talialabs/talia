//! Scheduled tasks: the list as the server publishes it while its page is shown, and what a person
//! does with one task.

use crate::app::notices::Notice;
use std::collections::HashSet;

use serde_json::Value;
use talia_native_client::events::Author;
use talia_native_client::scheduled::{self, List, Task};
use talia_native_client::thread::Kind;
use talia_native_client::time::Millis;
use talia_native_client::timeline::Row;
use talia_native_client::{Call, Follow, NOT_REACHED, News};

use super::Main;
use super::deliveries::Deliveries;
use super::schedule_form::Editor;
use super::settings::Page;

/// What a refused change of the page is called.
const FAILED: &str = "Could not update scheduled task";

#[derive(Default)]
pub struct State {
    /// The stream's number while it is followed.
    following: Option<u64>,
    /// None until the server has said it.
    list: Option<List>,
    /// Why the list cannot be had.
    lost: Option<String>,
    /// The tasks a call is under way for.
    busy: HashSet<String>,
    /// The task whose menu is open.
    menu: Option<String>,
    /// The task whose deletion is asked about.
    deleting: Option<String>,
    /// Why the last change was not made.
    problem: Option<String>,
    /// The dialog of a new or edited task, while it is open.
    pub(super) editor: Option<Box<Editor>>,
    /// Numbers the saves of the dialog, so that an answer finds the dialog that asked.
    pub(super) saves: u64,
    /// The dialog of a webhook's deliveries, while it is open.
    pub(super) deliveries: Option<Box<Deliveries>>,
    /// The task the page was opened for, and whether its dialog was opened.
    linked: Option<(String, bool)>,
}

impl Main {
    /// Follows the list while its page is shown, while the card has the thread's automations, and
    /// while a thread on screen shows the message of a task, which is told by the task's name.
    pub(super) fn sync_scheduled(&mut self) {
        let page = self.own_settings_page() == Some(Page::Scheduled);
        // Its buttons ask what this session may do.
        if page {
            self.ask_what_is_allowed();
        }
        if !page {
            self.scheduled.menu = None;
            self.scheduled.deleting = None;
            self.scheduled.editor = None;
            self.scheduled.deliveries = None;
            self.scheduled.problem = None;
            self.scheduled.linked = None;
        }
        let wanted = page || self.wants_automations() || self.shows_a_task();
        if wanted == self.scheduled.following.is_some() {
            return;
        }
        if let Some(number) = self.scheduled.following.take() {
            self.unfollow(number);
        }
        self.scheduled.lost = None;
        if !wanted {
            return;
        }
        let follow = Follow::always(scheduled::SUBSCRIBE, serde_json::json!({}));
        let number = self.follow(follow, |main, news| match news {
            News::Again => main.scheduled.lost = None,
            News::Values(values) => {
                if let Some(value) = values.last() {
                    main.set_scheduled(value);
                }
            }
            News::Ended(refusal) => {
                main.scheduled.lost = refusal.map(|refusal| refusal.text);
            }
        });
        self.scheduled.following = Some(number);
    }

    /// One value of the stream. Scenes give their own.
    pub fn set_scheduled(&mut self, value: &Value) {
        let list = List::read(value);
        let there = |id: &String| list.tasks.iter().any(|task| task.id == *id);
        self.scheduled.menu = self.scheduled.menu.take().filter(there);
        self.scheduled.deleting = self.scheduled.deleting.take().filter(there);
        let open = self.scheduled.deliveries.take();
        self.scheduled.deliveries = open.filter(|open| there(&open.task().to_owned()));
        self.scheduled.list = Some(list);
        self.scheduled.lost = None;
        self.open_linked_task();
        // A line that names a task is drawn again.
        if self.shows_a_task() {
            self.each_pane(Self::refold);
        }
        // The card may have automations now, and their buttons ask what is allowed.
        self.sync_details_card();
    }

    fn shows_a_task(&self) -> bool {
        let of_task = |row: &Row| {
            matches!(row, Row::Item(item)
                if matches!(item.kind, Kind::User { author: Author::Automation(Some(_)), .. }))
        };
        { self.panes().into_iter() }
            .filter_map(|pane| self.pane_ref(pane))
            .any(|pane| pane.rows.iter().any(|entry| of_task(&entry.row)))
    }

    /// The page of the tasks, with the dialog of this one as soon as the list has it.
    pub fn open_task(&mut self, id: &str) {
        self.open_settings(Page::Scheduled);
        self.scheduled.linked = Some((id.to_owned(), false));
        self.open_linked_task();
    }

    /// Once only: a dialog the user closed stays closed, and one they opened is not replaced.
    fn open_linked_task(&mut self) {
        let Some((id, false)) = self.scheduled.linked.clone() else {
            return;
        };
        if self.scheduled_task(&id).is_none() {
            return;
        }
        self.scheduled.linked = Some((id.clone(), true));
        if self.scheduled.editor.is_none() {
            self.edit_task(&id);
        }
    }

    /// The page was opened for a task the list does not have.
    #[must_use]
    pub fn linked_task_is_gone(&self) -> bool {
        let linked = self.scheduled.linked.as_ref();
        self.scheduled().is_some()
            && linked.is_some_and(|(id, _)| self.scheduled_task(id).is_none())
    }

    /// The tasks and the server's zone; none until heard.
    #[must_use]
    pub fn scheduled(&self) -> Option<&List> {
        self.scheduled.list.as_ref()
    }

    #[must_use]
    pub fn scheduled_task(&self, id: &str) -> Option<&Task> {
        self.scheduled()?.tasks.iter().find(|task| task.id == id)
    }

    #[must_use]
    pub fn scheduled_lost(&self) -> Option<&str> {
        self.scheduled.lost.as_deref()
    }

    #[must_use]
    pub fn scheduled_problem(&self) -> Option<&str> {
        self.scheduled.problem.as_deref()
    }

    #[must_use]
    pub fn task_is_busy(&self, id: &str) -> bool {
        self.scheduled.busy.contains(id)
    }

    #[must_use]
    pub fn task_menu(&self) -> Option<&str> {
        self.scheduled.menu.as_deref()
    }

    pub fn toggle_task_menu(&mut self, id: &str) {
        let open = self.scheduled.menu.as_deref() == Some(id);
        self.scheduled.menu = (!open).then(|| id.to_owned());
    }

    pub fn close_task_menu(&mut self) {
        self.scheduled.menu = None;
    }

    pub fn set_task_enabled(&mut self, id: &str, enabled: bool) {
        self.change_task(
            id,
            scheduled::SET_ENABLED,
            scheduled::set_enabled(id, enabled),
            FAILED,
        );
    }

    pub fn run_task(&mut self, id: &str) {
        self.change_task(id, scheduled::RUN_NOW, scheduled::task(id), FAILED);
    }

    #[must_use]
    pub fn deleting_task(&self) -> Option<&Task> {
        self.scheduled_task(self.scheduled.deleting.as_deref()?)
    }

    pub fn ask_delete_task(&mut self, id: &str) {
        self.scheduled.menu = None;
        self.scheduled.deleting = Some(id.to_owned());
    }

    pub fn answer_delete_task(&mut self, yes: bool) {
        let Some(id) = self.scheduled.deleting.take() else {
            return;
        };
        if yes {
            self.change_task(&id, scheduled::DELETE, scheduled::task(&id), FAILED);
        }
    }

    /// One change at a time for each task. What it changed comes over the stream. `failed` is what
    /// a refusal is called.
    pub(super) fn change_task(
        &mut self,
        id: &str,
        method: &'static str,
        payload: Value,
        failed: &'static str,
    ) {
        self.scheduled.menu = None;
        if !self.may_operate() || !self.scheduled.busy.insert(id.to_owned()) {
            return;
        }
        self.scheduled.problem = None;
        let title = (self.scheduled_task(id)).map_or_else(String::new, |task| task.title.clone());
        let id = id.to_owned();
        self.call(Call::change(method, payload), move |main, answer| {
            main.scheduled.busy.remove(&id);
            let Err(refusal) = answer else {
                return;
            };
            // Without an answer the change may well have been made: Run now pressed again
            // would run the task twice.
            let said = if refusal.tag == NOT_REACHED {
                "No answer came; it may have been done".to_owned()
            } else {
                format!("{failed}: {}", refusal.text)
            };
            // A closed page says nothing, and the change would be taken as made.
            if main.own_settings_page() != Some(Page::Scheduled) {
                main.notify(if refusal.tag == NOT_REACHED {
                    Notice::error(format!("\"{title}\": {said}"))
                } else {
                    let why = format!("\"{title}\": {}", refusal.text);
                    Notice::error(failed).text(why)
                });
            } else {
                main.scheduled.problem = Some(said);
            }
        });
    }

    /// When a time on the shown page reads differently next.
    #[must_use]
    pub(super) fn scheduled_changes_at(&self, now: Millis) -> Option<Millis> {
        let card = self.wants_automations() && !self.automations().is_empty();
        if self.own_settings_page() != Some(Page::Scheduled) && !card {
            return None;
        }
        let copied = (self.task_editor()).and_then(|editor| editor.hook.changes_at(now));
        let delivery = self.deliveries().and_then(|open| open.changes_at(now));
        let tasks = &self.scheduled()?.tasks;
        (tasks.iter())
            .filter(|task| task.enabled)
            .filter_map(|task| task.next_run)
            .map(|then| now + scheduled::relative_changes_in(then, now))
            .chain(copied)
            .chain(delivery)
            .min()
    }
}
