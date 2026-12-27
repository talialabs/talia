//! The remaining entries of a thread's menu: the menu under the title of the open thread, a new
//! title, a new thread on its branch, the move to another project: the state, and what changes it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use rune::{PointerPress, TextEdit};
use talia_native_client::Call;
use talia_native_client::shell::ThreadRow;
use talia_native_client::tabs::{Content, Target};
use talia_native_client::thread_groups;
use talia_native_client::thread_menu::{self as rules, Item, Support, Title};
use talia_native_client::threads::Mode;
use talia_native_client::threads::Ref;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::{self, Preset};
use talia_native_client::tidy::Tally;
use talia_native_client::time::Millis;
use talia_native_client::wire::Project;

use super::Main;
use super::notices::Notice;
use super::threads::Stage;

#[derive(Default)]
pub struct State {
    menu: Option<TitleMenu>,
    rename: Option<Rename>,
    moving: Option<Move>,
    /// The new titles that were asked for, by thread, until the server says how it ended.
    retitles: HashMap<String, Retitle>,
    /// The threads whose "Auto-settle behavior" or project is being changed.
    busy: HashSet<String>,
}

/// The menu under the title while it is open.
pub struct TitleMenu {
    pub thread: String,
    /// Where it was right-clicked; none where it hangs under the title.
    pub at: Option<PointerPress>,
    /// The ghost tab a second press keeps, and until when.
    keeps: Option<(String, f64)>,
    /// The times "Snooze" offers, as of when the menu opened.
    pub presets: Vec<Preset>,
    /// The entry whose list is open beside the menu.
    pub open: Option<Submenu>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submenu {
    Snooze,
    AutoSettle,
    Copy,
    Group,
}

/// The title of the open thread while it is being written over.
pub struct Rename {
    pub thread: String,
    pub text: TextEdit,
    original: String,
}

/// "Move thread to project" or "Continue without project" while it is open.
pub struct Move {
    pub thread: String,
    /// "Continue without project": nothing to choose.
    pub scratch: bool,
    pub search: TextEdit,
    pub chosen: Option<Choice>,
    /// The server is asked.
    pub pending: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Project(String),
    /// "No project".
    Scratch,
}

struct Retitle {
    command: String,
    answered: bool,
    /// Where it is one of several, what counts their ends.
    together: Option<Arc<Mutex<Tally>>>,
}

impl Main {
    /// What the server and this window offer for a thread's menu.
    #[must_use]
    pub fn menu_support(&self, row: &ThreadRow) -> Support {
        let config = self.server_config().value();
        let mut support = Support::read(config);
        let project = self.view.shell.projects.iter();
        support.scratch = { project }
            .filter(|project| project.id == row.project_id)
            .any(|project| self.is_scratch(project));
        support.links = !self.origin.is_empty();
        // Only the thread that a pane shows has a header to start one from.
        support.side_chats = self.pane_of(&row.id).is_some()
            && config["environment"]["capabilities"]["sideChats"] == true;
        support.elsewhere = self.continue_elsewhere(row);
        support.find = self.pane_of(&row.id).is_some() && config["threadFind"] == true;
        support.groups = thread_groups::enabled(config);
        support.guests = self.may_share_with_guests();
        support.read_only = self.session_denies_operate();
        support
    }

    /// Whether the thread has the menu under its title: one the server's list has.
    #[must_use]
    pub fn has_title_menu(&self, thread: &str) -> bool {
        self.listed(thread).is_some()
    }

    /// The row of the thread whose menu under the title is open, and the menu.
    #[must_use]
    pub fn title_menu(&self) -> Option<(&ThreadRow, &TitleMenu)> {
        let menu = self.thread_menu.menu.as_ref()?;
        Some((self.listed(&menu.thread)?, menu))
    }

    pub fn open_title_menu(&mut self, thread: &str, at: Option<PointerPress>, now: Millis) {
        if !self.has_title_menu(thread) {
            return;
        }
        self.close_row_menu();
        self.close_menu();
        // Whether this session may change anything.
        self.ask_what_is_allowed();
        self.thread_menu.menu = Some(TitleMenu {
            thread: thread.to_owned(),
            at,
            keeps: None,
            presets: snooze::presets(self.server_config().value(), now),
            open: None,
        });
    }

    /// The tab's part of the menu is gone: the rest goes with it.
    pub(super) fn drop_title_menu(&mut self) {
        self.thread_menu.menu = None;
    }

    pub fn close_title_menu(&mut self) {
        if self.thread_menu.menu.take().is_some() {
            self.close_tab_menu();
        }
    }

    /// The thread of a tab, if the list has it: it has the menu under its title.
    #[must_use]
    pub fn thread_of_tab(&self, tab: &str) -> Option<&str> {
        let tabs = &self.tab_pane()?.tabs;
        let tab = { tabs.iter() }.find(|one| one.id == tab && self.is_mine(one))?;
        let thread = match &tab.content {
            Content::Chat(Target::Thread(thread)) => thread.thread.as_str(),
            Content::Chat(Target::Draft(draft)) => draft.as_str(),
            _ => return None,
        };
        self.has_title_menu(thread).then_some(thread)
    }

    /// The shown title was pressed: its menu hangs under it. `until` is when a second press is no
    /// longer part of a double click, which a ghost tab is kept by.
    pub fn open_title_of_tab(&mut self, tab: &str, now: Millis, until: f64) {
        let ghost = self.shows_ghost(tab);
        self.open_tab_menu(tab, PointerPress { x: 0.0, y: 0.0 }, now);
        if let Some(menu) = &mut self.thread_menu.menu {
            menu.at = None;
            menu.keeps = ghost.then(|| (tab.to_owned(), until));
        }
    }

    /// The menu under the title was closed at `clock`. Its first press opened it, so the second
    /// press of a double click only closes it: that keeps a ghost tab.
    pub fn title_menu_closed(&mut self, clock: f64) {
        let keeps = self
            .thread_menu
            .menu
            .as_mut()
            .and_then(|menu| menu.keeps.take());
        if let Some((tab, until)) = keeps
            && clock <= until
        {
            self.keep_tab(&tab);
        }
        self.close_title_menu();
    }

    /// An entry that works on what a pane shows goes to that pane first.
    fn go_to(&mut self, thread: &str) {
        if self.thread_id() != Some(thread) {
            self.open_thread(thread);
        }
    }

    pub fn show_title_submenu(&mut self, which: Submenu, open: bool) {
        if let Some(menu) = &mut self.thread_menu.menu {
            if open {
                menu.open = Some(which);
            } else if menu.open == Some(which) {
                menu.open = None;
            }
        }
    }

    /// An entry of the menu under the title that needs neither the clipboard nor a list of its own.
    pub fn title_action(&mut self, thread: &str, item: Item) {
        self.close_title_menu();
        let action = match item {
            Item::Pin => RowAction::Pin,
            Item::Unpin => RowAction::Unpin,
            Item::Settle => RowAction::Settle,
            Item::Unsettle => RowAction::Unsettle,
            Item::Wake => RowAction::Wake,
            Item::MarkUnread => RowAction::MarkUnread,
            Item::Retitle => RowAction::RegenerateTitle,
            Item::Archive => RowAction::Archive,
            Item::Delete => RowAction::Delete,
            Item::NewThread => return self.new_thread_on_branch(thread),
            Item::Rename => return self.start_title_rename(thread),
            Item::NewSideChat => return self.side_chat_of(thread),
            Item::ContinueElsewhere => return self.ask_move(thread),
            Item::Move => return self.open_move(thread),
            Item::ShareWithGuest => return self.open_guest_share(thread),
            Item::TurnIntoProject => return self.turn_into_project(thread),
            Item::ProjectSettings => {
                let project = self.listed(thread).map(|row| row.project_id.clone());
                if let Some(project) = project {
                    self.set_up_project(&project);
                }
                return;
            }
            // The view opens its field, which takes the keyboard.
            Item::Find => return self.go_to(thread),
            // Both are the app's to do: a group is of no one server.
            Item::Group | Item::Ungroup => return,
            Item::Snooze | Item::AutoSettle | Item::CopyLink | Item::CopyOther => return,
        };
        self.row_action(thread, action);
    }

    fn side_chat_of(&mut self, thread: &str) {
        self.go_to(thread);
        match self.side_chat_unavailable() {
            Some(why) => {
                self.notify(Notice::error("Could not start a side chat").text(why));
            }
            None => {
                self.new_side_chat(String::new());
            }
        }
    }

    /// A new thread on the branch, and in the worktree, of this one (`handleNewThread`).
    pub fn new_thread_on_branch(&mut self, thread: &str) {
        let Some(row) = self.listed(thread) else {
            return;
        };
        let Some(branch) = row.branch.clone() else {
            return;
        };
        let worktree = row.worktree.then(|| row.cwd.clone());
        let project = row.project_id.clone();
        if !{ self.view.shell.projects.iter() }.any(|one| one.id == project) {
            self.notify(Notice::error("Could not create thread"));
            return;
        }
        if !self.writing_in_settings() && self.settings_page().is_some() {
            self.close_settings();
        }
        self.leave_usage();
        if self.pane_of(thread).is_some() {
            self.go_to(thread);
        }
        self.new_thread_in(&project);
        let Some(id) = self.new_draft().map(|draft| draft.row.id.clone()) else {
            return;
        };
        self.drop_picks();
        if let Some(draft) = self.threads.draft_mut(&id) {
            if draft.stage != Stage::Writing {
                return;
            }
            draft.mode = Some(match worktree {
                Some(_) => Mode::Worktree,
                None => Mode::Checkout,
            });
            draft.base = Some(Ref {
                name: branch,
                ..Ref::default()
            });
            draft.from_origin = Some(false);
            draft.checkout = None;
            draft.hold(worktree);
        }
        self.reload_refs();
    }

    /// Whether a new title is being asked for: it is not asked for twice.
    #[must_use]
    pub fn retitling(&self, row: &ThreadRow) -> bool {
        let asked = self.thread_menu.retitles.get(&row.id);
        row.retitling || asked.is_some_and(|asked| !asked.answered)
    }

    /// Asks the server's agent for a new title.
    pub fn regenerate_title(&mut self, thread: &str) {
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        if self.retitling(&row) {
            return;
        }
        let command = self.new_id("command");
        let payload = talia_native_client::threads::actions::regenerate_title(&command, thread);
        let together = self.sending_batch(&row, RowAction::RegenerateTitle);
        let asked = Retitle {
            command: command.clone(),
            answered: false,
            together: together.clone(),
        };
        self.thread_menu.retitles.insert(row.id.clone(), asked);
        let id = row.id.clone();
        self.call(Call::command(payload), move |main, answer| {
            let asked = main.thread_menu.retitles.get_mut(&id);
            let Some(asked) = asked.filter(|asked| asked.command == command) else {
                return;
            };
            match answer {
                Ok(_) => asked.answered = true,
                Err(refusal) => {
                    main.thread_menu.retitles.remove(&id);
                    let action = RowAction::RegenerateTitle;
                    main.row_answered(together, &id, action, Some(refusal.text));
                }
            }
        });
    }

    /// Says how the titles that were asked for ended, once the list says it.
    pub(super) fn titles_answered(&mut self) {
        if self.thread_menu.retitles.is_empty() {
            return;
        }
        let mut said = Vec::new();
        let shell = &self.view.shell;
        self.thread_menu.retitles.retain(|thread, asked| {
            // A thread that is gone has nothing more to say.
            let Some(row) = shell.thread(thread) else {
                if shell.loaded {
                    let together = asked.together.take();
                    said.extend(together.map(|told| (thread.clone(), Some(told), Title::Renamed)));
                }
                return !shell.loaded;
            };
            let outcome = row.menu.retitled.as_ref();
            match outcome.filter(|outcome| outcome.request == asked.command) {
                Some(outcome) => {
                    let together = asked.together.take();
                    said.push((thread.clone(), together, outcome.said()));
                    false
                }
                None => true,
            }
        });
        for (thread, together, title) in said {
            if let Some(told) = together {
                self.title_ended(&told, &thread, title);
                continue;
            }
            match title {
                Title::Renamed => {}
                Title::Kept => {
                    let notice = Notice::info("Title kept");
                    self.notify(notice.text("The current title already fits this thread."));
                }
                Title::Failed(why) => {
                    let title = RowAction::RegenerateTitle.failed();
                    self.notify(Notice::error(title).text(why));
                }
            }
        }
    }

    /// "Auto-settle behavior": follow the settings, or never.
    pub fn set_auto_settle(&mut self, thread: &str, enabled: bool) {
        self.close_title_menu();
        if !self.thread_menu.busy.insert(thread.to_owned()) {
            return;
        }
        let command = self.new_id("command");
        let payload = rules::auto_settle(&command, thread, enabled);
        let id = thread.to_owned();
        self.call(Call::command(payload), move |main, answer| {
            main.thread_menu.busy.remove(&id);
            if let Err(refusal) = answer {
                let notice = Notice::error("Failed to update auto-settle");
                main.notify(notice.text(refusal.text));
            }
        });
    }

    /// Makes a project of the folder of a thread that has none.
    pub fn turn_into_project(&mut self, thread: &str) {
        let Some(title) = self.listed(thread).map(|row| row.title.clone()) else {
            return;
        };
        if !self.thread_menu.busy.insert(thread.to_owned()) {
            return;
        }
        let id = thread.to_owned();
        let call = Call::change("projects.createFromThread", rules::from_thread(thread));
        self.call(call, move |main, answer| {
            main.thread_menu.busy.remove(&id);
            match answer {
                Ok(_) => {
                    main.notify(Notice::success("Project created").text(title));
                }
                Err(refusal) => {
                    let notice = Notice::error("Could not turn thread into a project");
                    main.notify(notice.text(refusal.text));
                }
            }
        });
    }

    /// Whether the thread can go on in another folder now, by this session on this server.
    #[must_use]
    pub fn may_change_folder(&self, row: &ThreadRow) -> bool {
        let support = self.menu_support(row);
        support.moves && !support.read_only && row.menu.refolds && row.can_archive
    }

    /// The same without its project. A side chat stays in that of its thread.
    #[must_use]
    pub fn may_leave_project(&self, row: &ThreadRow) -> bool {
        row.menu.movable && self.may_change_folder(row)
    }

    /// "Continue without project" of a thread whose folder is gone: asks first.
    pub fn open_leave_project(&mut self, thread: &str) {
        if !self
            .listed(thread)
            .is_some_and(|row| self.may_leave_project(row))
        {
            return;
        }
        self.open_move(thread);
        if let Some(moving) = &mut self.thread_menu.moving {
            moving.scratch = true;
        }
    }

    pub fn open_move(&mut self, thread: &str) {
        let Some(row) = self.listed(thread) else {
            return;
        };
        if !row.menu.movable || !row.can_archive {
            return;
        }
        self.thread_menu.moving = Some(Move {
            thread: thread.to_owned(),
            scratch: false,
            search: TextEdit::new(""),
            chosen: None,
            pending: false,
            error: None,
        });
    }

    /// The thread being moved and the dialog, while the list has the thread.
    #[must_use]
    pub fn moving(&self) -> Option<(&ThreadRow, &Move)> {
        let moving = self.thread_menu.moving.as_ref()?;
        Some((self.listed(&moving.thread)?, moving))
    }

    pub fn move_search(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.thread_menu.moving.as_mut()?.search)
    }

    /// The projects the dialog lists, and whether "No project" is offered.
    #[must_use]
    pub fn move_destinations(&self) -> (Vec<&Arc<Project>>, bool) {
        let Some((row, moving)) = self.moving() else {
            return (Vec::new(), false);
        };
        let query = &moving.search.text;
        let projects = rules::destinations(
            &self.view.shell.projects,
            row,
            |project| self.is_scratch(project),
            query,
        );
        let in_none = { self.view.shell.projects.iter() }
            .filter(|project| project.id == row.project_id)
            .any(|project| self.is_scratch(project));
        (projects, rules::offers_none(query, in_none))
    }

    /// What is chosen, while the list shows it.
    #[must_use]
    pub fn move_chosen(&self) -> Option<Choice> {
        let moving = self.thread_menu.moving.as_ref()?;
        if moving.scratch {
            return Some(Choice::Scratch);
        }
        let chosen = moving.chosen.clone()?;
        let (projects, none) = self.move_destinations();
        let shown = match &chosen {
            Choice::Project(id) => projects.iter().any(|one| one.id == *id),
            Choice::Scratch => none,
        };
        shown.then_some(chosen)
    }

    pub fn choose_destination(&mut self, choice: Choice) {
        if let Some(moving) = self.thread_menu.moving.as_mut().filter(|one| !one.pending) {
            moving.chosen = Some(choice);
        }
    }

    /// "Cancel", Escape, a press beside it: none while the server is asked.
    pub fn close_move(&mut self) {
        if self
            .thread_menu
            .moving
            .as_ref()
            .is_some_and(|one| !one.pending)
        {
            self.thread_menu.moving = None;
        }
    }

    /// Escape in the search field empties it first.
    pub fn clear_move_search(&mut self) -> bool {
        match &mut self.thread_menu.moving {
            Some(moving) if !moving.search.text.is_empty() => {
                moving.search.replace_text(String::new());
                true
            }
            _ => false,
        }
    }

    pub fn submit_move(&mut self) {
        let Some(chosen) = self.move_chosen() else {
            return;
        };
        let Some(moving) = self.thread_menu.moving.as_mut().filter(|one| !one.pending) else {
            return;
        };
        (moving.pending, moving.error) = (true, None);
        let thread = moving.thread.clone();
        let project = match &chosen {
            Choice::Project(id) => Some(id.as_str()),
            Choice::Scratch => None,
        };
        let call = Call::change("threads.moveWorkspace", rules::move_to(&thread, project));
        self.call(call, move |main, answer| {
            let open = main.thread_menu.moving.as_mut();
            let open = open.filter(|one| one.thread == thread);
            match answer {
                Ok(_) => {
                    if open.is_some() {
                        main.thread_menu.moving = None;
                    }
                    main.notify(Notice::success("Thread workspace updated"));
                }
                Err(refusal) => {
                    let why = match refusal.text.as_str() {
                        "" => "Could not change the workspace.".to_owned(),
                        text => text.to_owned(),
                    };
                    if let Some(open) = open {
                        (open.pending, open.error) = (false, Some(why));
                    } else {
                        let notice = Notice::error("Could not change the workspace.");
                        main.notify(notice.text(why));
                    }
                }
            }
        });
    }

    pub fn start_title_rename(&mut self, thread: &str) {
        self.close_title_menu();
        // The field stands in the tab that is shown.
        self.go_to(thread);
        if let Some(row) = self.listed(thread) {
            self.thread_menu.rename = Some(Rename {
                thread: thread.to_owned(),
                text: TextEdit::new(row.title.clone()),
                original: row.title.clone(),
            });
        }
    }

    /// The title being written over.
    #[must_use]
    pub fn title_rename(&self) -> Option<&Rename> {
        self.thread_menu.rename.as_ref()
    }

    pub fn title_rename_text(&mut self) -> Option<&mut TextEdit> {
        self.thread_menu
            .rename
            .as_mut()
            .map(|rename| &mut rename.text)
    }

    pub fn cancel_title_rename(&mut self) {
        self.thread_menu.rename = None;
    }

    pub fn commit_title_rename(&mut self) {
        if let Some(rename) = self.thread_menu.rename.take() {
            self.rename_thread(rename.thread, &rename.text.text, &rename.original);
        }
    }
}
