//! Scheduled tasks: the list as the server publishes it while its page is shown, and what a person
//! does with one task.

use crate::app::notices::Notice;
use std::collections::HashSet;

use rune::{Tx, WakeKey};
use serde_json::Value;
use talia_native_client::connection::State as Connection;
use talia_native_client::events::Author;
use talia_native_client::scheduled::{self, List, Task};
use talia_native_client::shell::groups::groups;
use talia_native_client::thread::Kind;
use talia_native_client::time::Millis;
use talia_native_client::timeline::Row;
use talia_native_client::{Call, Follow, NOT_REACHED, News};

use super::deliveries::Deliveries;
use super::schedule_form::Editor;
use super::settings::Page;
use super::{App, Main};

/// Wakes the app when a time of another machine's task reads differently.
const WAKE: WakeKey = WakeKey::new(181);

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
    /// The task of another machine whose deletion is asked about here.
    deleting_there: Option<(String, String)>,
    /// The page of another machine's screen is shown, and lists this server's tasks.
    watched: bool,
    /// A task of another machine is being written over this one's page.
    pub(super) written_there: bool,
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
        // Listed there, or on the page of another machine's screen.
        let listed = page || self.scheduled.watched;
        // Its buttons ask what this session may do.
        if listed {
            self.ask_what_is_allowed();
        }
        if !page {
            self.scheduled.deleting_there = None;
            self.scheduled.linked = None;
        }
        if !listed {
            if self.scheduled.editor.take().is_some() {
                self.close_choice();
            }
            self.scheduled.deliveries = None;
            self.scheduled.menu = None;
            self.scheduled.deleting = None;
        }
        let wanted = listed || self.wants_automations() || self.shows_a_task();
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

    /// The dialog of a task or of its deliveries is open.
    fn has_task_dialog(&self) -> bool {
        self.scheduled.editor.is_some() || self.scheduled.deliveries.is_some()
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

    /// The tasks whose runs go to one of these threads, as far as the list was last heard: they
    /// are deleted with it.
    pub(crate) fn tasks_of_threads(&self, threads: &[&str]) -> Vec<String> {
        let tasks = self.scheduled().into_iter().flat_map(|list| &list.tasks);
        tasks
            .filter(|task| { task.thread.as_deref() }.is_some_and(|one| threads.contains(&one)))
            .map(|task| task.title.clone())
            .collect()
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
        self.scheduled.deleting_there = None;
        self.scheduled.deleting = Some(id.to_owned());
    }

    pub fn answer_delete_task(&mut self, yes: bool) {
        // "No" also answers the question about another machine's task.
        self.scheduled.deleting_there = None;
        let Some(id) = self.scheduled.deleting.take() else {
            return;
        };
        if yes {
            self.delete_task(&id);
        }
    }

    fn delete_task(&mut self, id: &str) {
        self.change_task(id, scheduled::DELETE, scheduled::task(id), FAILED);
    }

    /// The machine and the task of another machine that the person is asked about.
    #[must_use]
    pub(crate) fn deleting_there(&self) -> Option<(&str, &str)> {
        let asked = self.scheduled.deleting_there.as_ref();
        asked.map(|(environment, id)| (environment.as_str(), id.as_str()))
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
            if main.own_settings_page() != Some(Page::Scheduled) && !main.scheduled.watched {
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
        let listed = self.own_settings_page() == Some(Page::Scheduled) || self.scheduled.watched;
        if !listed && !card {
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

/// A machine on the page, where there is more than one.
pub(crate) struct Listed<'a> {
    /// None: the shown one.
    pub elsewhere: Option<&'a str>,
    pub label: String,
    /// None where this device has no screen of it.
    pub screen: Option<&'a Main>,
}

impl App {
    /// The machines of the page, in the known order; none where there is one only.
    pub(crate) fn listed_machines<'a>(&'a self, main: &'a Main) -> Vec<Listed<'a>> {
        if self.machines.known.len() < 2 {
            return Vec::new();
        }
        let shown = self.fronted();
        let known = self.machines.known.iter();
        let known = known.filter(|one| !self.is_switched_off(&one.environment_id));
        let listed = known.map(|known| {
            let environment = known.environment_id.as_str();
            let elsewhere = (environment != shown).then_some(environment);
            let screen = elsewhere.map_or(Some(main), |there| self.screen_of(there));
            let label = screen.map_or_else(
                || known.label.clone(),
                |screen| self.machine_name(environment, screen),
            );
            Listed {
                elsewhere,
                label,
                screen,
            }
        });
        listed.collect()
    }

    /// The projects the page is about, each with the server that has it: the copies of the one
    /// that is chosen over the page. None while it is about all of them. The page is the screen's
    /// with the keyboard, also while a dialog on it is given to another machine.
    pub(crate) fn scheduled_scope(&self) -> Option<Vec<(String, String)>> {
        let home = self.window.lender.as_deref().unwrap_or(self.fronted());
        let page = if home == self.fronted() {
            self.front_main()
        } else {
            self.machines.parked(home)
        }?;
        if page.settings_page() != Some(Page::Scheduled) {
            return None;
        }
        let shown = page.settings_scope()?;
        // As it was chosen: the shown machine need not have it.
        let chosen = page.everywhere.remembered.chosen_project();
        let (server, project) = chosen.map_or((home, shown), |of| (&of.server, &of.project));
        let mut lists: Vec<(&str, &Main)> = self.all_screens().collect();
        // A screen without a machine's id, as with one server alone, is not among them.
        if !lists.iter().any(|(id, _)| *id == home) {
            lists.push((home, page));
        }
        let projects = lists
            .iter()
            .map(|(id, main)| (*id, &main.view.shell.projects[..]));
        let groups = groups(projects, server, &page.grouping_rules());
        let group = groups.iter().find(|group| {
            let mut members = group.members.iter();
            members.any(|one| one.server == server && one.project.id == *project)
        });
        // Only one that the page offers: it has the folders of its own machine.
        let only = page.everywhere.remembered.chosen_checkout();
        let only = only.filter(|of| of.server == home);
        Some(match group {
            Some(group) => (group.members.iter())
                .filter(|one| {
                    only.is_none_or(|of| one.server == of.server && one.project.id == of.project)
                })
                .map(|one| (one.server.to_owned(), one.project.id.clone()))
                .collect(),
            // Deleted meanwhile: it has no tasks, and none can be made for it.
            None => Vec::new(),
        })
    }

    /// The screen that a row of the page belongs to: what is done with a task is told to its own
    /// machine.
    pub(crate) fn task_screen(&mut self, elsewhere: Option<&str>) -> Option<&mut Main> {
        match elsewhere {
            None => self.main_mut(),
            Some(there) => self.screen_of_mut(there),
        }
    }

    /// The other machine whose task's dialog is open over the page.
    pub(crate) fn task_dialog_there(&self) -> Option<&str> {
        let mut parked = self.machines.every_parked_by_id();
        let found = parked.find(|(_, main)| main.scheduled.watched && main.has_task_dialog());
        found.map(|(environment, _)| environment)
    }

    /// One menu of a task is open at a time, whichever machine's.
    pub(crate) fn close_task_menus(&mut self) {
        for main in self.machines.every_parked() {
            main.close_task_menu();
        }
        if let Some(main) = self.main_mut() {
            main.close_task_menu();
        }
    }

    /// Asks before a task of another machine is deleted.
    pub(crate) fn ask_delete_there(&mut self, environment: &str, id: &str) {
        self.close_task_menus();
        if let Some(main) = self.main_mut() {
            main.scheduled.deleting = None;
            main.scheduled.deleting_there = Some((environment.to_owned(), id.to_owned()));
        }
    }

    /// The person said yes to that question.
    pub(crate) fn delete_there(&mut self) {
        let asked = self.main_mut();
        let Some((environment, id)) = asked.and_then(|main| main.scheduled.deleting_there.take())
        else {
            return;
        };
        if let Some(there) = self.screen_of_mut(&environment) {
            there.delete_task(&id);
        }
    }

    /// While the page is shown, every other connected machine's tasks are followed too. True when
    /// that changed, or a time of one of them reads differently now.
    pub(crate) fn tasks_tick(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let shown = (self.main()).is_some_and(|main| main.settings_page() == Some(Page::Scheduled));
        let mut changed = false;
        // What was watched from elsewhere may have come to the screen.
        if let Some(main) = self.main_mut()
            && std::mem::take(&mut main.scheduled.watched)
        {
            main.sync_scheduled();
            changed = true;
        }
        // What was refused is said until the page is left, also of a machine that went away
        // meanwhile: a run that got no answer would else look as if it had never been asked.
        if !shown {
            if let Some(main) = self.main_mut() {
                changed |= main.scheduled.problem.take().is_some();
            }
            for main in self.machines.every_parked() {
                changed |= main.scheduled.problem.take().is_some();
            }
        }
        let mut due = None;
        for main in self.machines.every_parked() {
            // What is written in a dialog stays while its machine is away.
            let connected = matches!(main.view.connection, Connection::Connected { .. });
            let watch = shown && (connected || main.scheduled.watched && main.has_task_dialog());
            if main.scheduled.watched != watch {
                main.scheduled.watched = watch;
                main.sync_scheduled();
                changed = true;
            }
            if watch {
                due = due.into_iter().chain(main.scheduled_changes_at(now)).min();
            }
        }
        let written = { self.machines.parked_screens() }
            .any(|main| main.scheduled.watched && main.task_editor().is_some());
        if let Some(main) = self.main_mut() {
            main.scheduled.written_there = written;
        }
        changed |= self.tasks_due.is_some_and(|then| now >= then);
        self.tasks_due = due;
        if let Some(due) = due {
            tx.wake_at_unix_key(WAKE, due);
        }
        changed
    }
}
