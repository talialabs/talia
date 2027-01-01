//! What the palette's entries for the open thread do: copying what is in front, and restarting the
//! agent's session.

use rune::Tx;
use serde_json::json;
use talia_native_client::forks::lineage;
use talia_native_client::palette_rest::{self as copy, PromptContext, Shown, Target};
use talia_native_client::settings as server_settings;
use talia_native_client::tabs::{Content, Direction, Ids, Layout};
use talia_native_client::thread_pulls;
use talia_native_client::threads::actions::thread_link;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::notices::Notice;
use super::right::Surface;
use super::threads::menu::Copied;
use super::*;
use crate::tabs_view;

/// The layout's commands the palette lists (`LAYOUT_ENTRIES`), with the words only each has. The
/// app has no filled pane and no rows of workspaces.
pub(super) const LAYOUT: &[(&str, &str, &[&str])] = &[
    ("layout.splitRight", "New pane to the right", &["split"]),
    ("layout.splitDown", "New pane below", &["split"]),
    ("layout.focusLeft", "Focus pane on the left", &[]),
    ("layout.focusRight", "Focus pane on the right", &[]),
    ("layout.focusUp", "Focus pane above", &[]),
    ("layout.focusDown", "Focus pane below", &[]),
    ("layout.moveLeft", "Move pane left", &["swap"]),
    ("layout.moveRight", "Move pane right", &["swap"]),
    ("layout.moveUp", "Move pane up", &["swap"]),
    ("layout.moveDown", "Move pane down", &["swap"]),
    ("layout.focusFirstColumn", "Focus first column", &[]),
    ("layout.focusLastColumn", "Focus last column", &[]),
    (
        "layout.cycleColumnWidth",
        "Column width \u{2153} \u{bd} \u{2154}",
        &["resize"],
    ),
    ("layout.pullLeft", "Pull pane into the left column", &[]),
    ("layout.pullRight", "Push pane out to its own column", &[]),
];

fn change(command: &str, layout: &mut Layout, ids: Ids) {
    let new_side = |layout: &mut Layout, side, ids: Ids| {
        let launcher = Content::launcher(None, ids);
        layout.open_side(launcher, side, ids);
    };
    match command {
        "layout.splitRight" => new_side(layout, Direction::Right, ids),
        "layout.splitDown" => new_side(layout, Direction::Down, ids),
        "layout.focusLeft" => layout.focus_direction(Direction::Left, ids),
        "layout.focusRight" => layout.focus_direction(Direction::Right, ids),
        "layout.focusUp" => layout.focus_direction(Direction::Up, ids),
        "layout.focusDown" => layout.focus_direction(Direction::Down, ids),
        "layout.moveLeft" => layout.shift(Direction::Left, ids),
        "layout.moveRight" => layout.shift(Direction::Right, ids),
        "layout.moveUp" => layout.move_focused(Direction::Up, ids),
        "layout.moveDown" => layout.move_focused(Direction::Down, ids),
        "layout.focusFirstColumn" => layout.focus_edge(false, ids),
        "layout.focusLastColumn" => layout.focus_edge(true, ids),
        "layout.cycleColumnWidth" => {
            let pane = layout.pane().map(|pane| pane.id.clone());
            let column = pane.and_then(|pane| {
                let mut columns = layout.workspace().columns.iter();
                let has = columns.find(|column| column.panes.iter().any(|one| one.id == pane))?;
                Some(has.id.clone())
            });
            if let Some(column) = column {
                layout.cycle_width(&column);
            }
        }
        "layout.pullLeft" => layout.pull(false, ids),
        "layout.pullRight" => layout.pull(true, ids),
        _ => {}
    }
}

/// The parts of the window the keys go round (`workspaceFocus.ts`).
#[derive(PartialEq, Eq)]
enum Area {
    Sidebar,
    /// A conversation, or what stands beside one, of whichever server: its place.
    Pane(String),
    /// The messages over the window.
    Messages,
}

/// Whether a prompt link can carry these words, wherever the web app is served.
pub(crate) fn links(words: &str) -> bool {
    let words = talia_native_client::quotes::labelled(words);
    copy::prompt_link("http://localhost", &words, PromptContext::default()).is_some()
}

impl Main {
    /// The link that opens a thread from anywhere.
    fn link_of(&self, thread: &str) -> Option<String> {
        let link = || thread_link(&self.origin, &self.quotes.environment, thread);
        Some(&self.origin)
            .filter(|origin| !origin.is_empty())
            .map(|_| link())
    }

    /// What `thread.copyReference` copies now; none without a thread in front.
    #[must_use]
    pub fn reference(&self) -> Option<Target> {
        let thread = self.thread_in_front()?;
        let link = self.link_of(thread);
        let request = self.thread_pull().map(|pull| pull.url);
        let root = self.project_folder().unwrap_or_default();
        let held;
        let shown = match self.surface() {
            Some(Surface::File(path)) => Shown::File { path, root: &root },
            Some(Surface::Files) => Shown::Files { root: &root },
            Some(Surface::PullRequest {
                repository, number, ..
            }) => {
                let linked = self.linked_pulls();
                let one = thread_pulls::visible(&linked)
                    .find(|one| one.number == *number && one.repository == *repository);
                held = one.map(|one| one.url.clone()).or_else(|| {
                    let detail = self.pull_page()?.detail.as_ref()?;
                    Some(detail.url.clone())
                });
                Shown::Pull(held.as_deref().unwrap_or_default())
            }
            Some(Surface::Issue { key, .. }) => {
                let issues = self.thread_row().map(|row| &row.issues);
                let one = issues.and_then(|all| all.iter().find(|one| one.display_key == *key));
                Shown::Issue(one.map_or("", |one| &one.url))
            }
            Some(Surface::Browser(tab)) => {
                Shown::Browser(self.browser_tab(tab).map_or("", |tab| &tab.url))
            }
            Some(Surface::Diff) => self.diff_commit().map_or(Shown::Nothing, Shown::Commit),
            Some(Surface::Side(side)) => {
                held = self.link_of(side);
                held.as_deref().map_or(Shown::Nothing, Shown::Side)
            }
            _ => Shown::Nothing,
        };
        copy::reference(shown, request.as_deref(), link.as_deref())
    }

    /// The same where the keyboard is: in a side chat it is that chat's.
    pub(crate) fn reference_here(&self) -> Option<Target> {
        match self.side_has_keyboard() {
            Some(side) => self.side_reference(side),
            None => self.reference(),
        }
    }

    /// The pull request linked to the side chat, or else the link that opens it. That of its branch
    /// is not its own: it works in the folder of its thread.
    fn side_reference(&self, side: &str) -> Option<Target> {
        let linked = self.view.shell.thread(side).and_then(|row| {
            let pull = row.pull.as_ref()?;
            let by_hand = { row.linked_pull.iter() }.any(|one| one.url == pull.url);
            let own = by_hand || row.pulls.iter().any(|one| one.url == pull.url);
            own.then_some(&*pull.url)
        });
        copy::reference(Shown::Nothing, linked, self.link_of(side).as_deref())
    }

    /// The own link of the thread, or of the side chat with the keyboard, where the first row copies
    /// something else (`Copy link` of the menu).
    #[must_use]
    pub(super) fn own_link(&self, reference: Option<&Target>) -> Option<Target> {
        let here = self
            .side_has_keyboard()
            .or_else(|| self.thread_in_front())?;
        let own = copy::thread(&self.link_of(here)?);
        Some(own).filter(|own| reference.is_none_or(|one| one.value != own.value))
    }

    /// Says that `value` is on the clipboard now.
    pub(crate) fn copied_reference(&mut self, done: &'static str, value: &str) {
        self.notify(Notice::success(done).text(value.to_owned()));
    }

    /// The open thread has a session that can be restarted, and no restart is under way.
    pub(super) fn can_restart(&self) -> bool {
        let Some(thread) = self.thread_in_front() else {
            return false;
        };
        self.links_pulls()
            && !self.palette.restarting.contains(thread)
            && self.thread().is_some_and(|view| view.id == thread)
    }

    /// "Restart agent session": every session is let go, then the agent is read again, so that the
    /// next message starts it anew.
    pub fn restart_agent_session(&mut self, thread: &str) {
        if !self.can_restart() || self.thread_in_front() != Some(thread) {
            return;
        }
        let Some(view) = self.thread() else { return };
        let sessions: Vec<String> = (view.origins.sessions.sessions.iter())
            .map(|(id, _)| id.clone())
            .collect();
        let command = self.new_id("command");
        self.palette.restarting.insert(thread.to_owned());
        self.let_go(command, thread.to_owned(), sessions);
    }

    fn let_go(&mut self, command: String, thread: String, mut sessions: Vec<String>) {
        if sessions.is_empty() {
            self.read_agent_again(thread);
            return;
        }
        let session = sessions.remove(0);
        let payload = lineage::detach(&command, &thread, &session);
        let call = Call::change("orchestration.dispatchCommand", payload);
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.let_go(command, thread, sessions),
            Err(refusal) => {
                main.palette.restarting.remove(&thread);
                let title = "Could not restart agent session";
                main.notify(Notice::error(title).text(why(&refusal)));
            }
        });
    }

    fn read_agent_again(&mut self, thread: String) {
        let Some(row) = self.listed(&thread) else {
            self.palette.restarting.remove(&thread);
            return;
        };
        let payload = json!({
            "instanceId": row.selection.instance_id, "cwd": row.cwd, "fresh": true,
            "workspaceSnapshotsOnDemand": true,
        });
        self.notify(
            Notice::success("Agent session will restart")
                .text("Your next message restarts the agent. This conversation is kept."),
        );
        let call = Call::change("server.refreshProviders", payload);
        self.call(call, move |main, answer| {
            main.palette.restarting.remove(&thread);
            if let Err(refusal) = answer {
                let title = "Could not read the agent's skills and tools again";
                main.notify(Notice::error(title).text(refusal.text.clone()));
            }
        });
    }

    /// The settings or the usage lie over the panes. Any other page is in one of them.
    pub(crate) fn panes_covered(&self) -> bool {
        self.covers_panes() || self.settings_page().is_some()
    }

    /// The layout command would change something now.
    pub(super) fn can_lay_out(&self, command: &str) -> bool {
        if self.panes_covered() {
            return false;
        }
        let Some(before) = self.layout_as_it_is() else {
            return false;
        };
        let mut after = before.clone();
        let mut count = 0;
        let ids = &mut |kind: &str| {
            count += 1;
            format!("{kind}-dry-{count}")
        };
        change(command, &mut after, ids);
        // Such as the side panel, which stays the last column.
        self.companions().clone().settle(&before, &mut after, ids);
        after != before
    }

    /// Runs a layout command; false where it would change nothing.
    pub(crate) fn lay_out(&mut self, command: &str) -> bool {
        if !self.can_lay_out(command) {
            return false;
        }
        self.rearrange(|layout, ids| change(command, layout, ids));
        true
    }

    /// `workspace.focusNext` and `Previous`: the keyboard goes to the next part of the window.
    pub(crate) fn focus_area(&mut self, back: bool, tx: &mut Tx) -> bool {
        if self.panes_covered() {
            return false;
        }
        let sidebar = (!self.sidebar_hidden).then_some(Area::Sidebar);
        let columns = self.columns(|pane| Some(pane.id.clone())).into_iter();
        let panes = columns.flat_map(|column| column.panes);
        let mut panes: Vec<String> = panes.map(|(pane, _)| pane).collect();
        if panes.is_empty() {
            // Nothing was opened yet.
            panes.push(String::new());
        }
        // The messages are the last, while one is shown.
        let messages = self.any_notice_shown().then_some(Area::Messages);
        let areas: Vec<Area> = { sidebar.into_iter() }
            .chain(panes.into_iter().map(Area::Pane))
            .chain(messages)
            .collect();
        if areas.len() < 2 {
            return false;
        }
        let path = tx.focused_path().unwrap_or_default();
        let now = if path
            .split('/')
            .any(|step| step == crate::notices_view::NOTICES)
        {
            Area::Messages
        } else if path.split('/').any(|step| step == "sidebar") {
            Area::Sidebar
        } else {
            let front = self.layout().and_then(Layout::pane);
            Area::Pane(front.map(|pane| pane.id.clone()).unwrap_or_default())
        };
        let at = areas.iter().position(|one| *one == now).unwrap_or(0);
        let step = if back { areas.len() - 1 } else { 1 };
        match &areas[(at + step) % areas.len()] {
            Area::Sidebar => tx.focus_next_in("sidebar", true),
            Area::Messages => {
                self.focus_notices(tx);
            }
            Area::Pane(pane) => {
                self.focus_place(pane);
                tabs_view::focus(self, tx);
            }
        }
        true
    }

    /// A link that opens a new thread with what is written in the message field. With `context`,
    /// with the repository and the model too, where the project has a repository.
    pub(super) fn prompt_link(&self, context: bool) -> Option<String> {
        self.thread_in_front()?;
        let row = self.thread_row()?;
        let words = talia_native_client::quotes::labelled(&self.draft_words());
        if !context {
            return copy::prompt_link(&self.origin, &words, PromptContext::default());
        }
        let projects = self.view.shell.projects.iter();
        let project = projects.into_iter().find(|one| one.id == row.project_id)?;
        let identity = project.repository_identity.as_ref()?;
        copy::repository(identity)?;
        let selection = self.selection();
        let providers = server_settings::providers(self.server_config());
        let provider = selection.as_ref().and_then(|chosen| {
            let mut all = providers.iter();
            all.find(|one| one.instance == chosen.instance_id)
        });
        let context = PromptContext {
            repository: Some(identity),
            provider: provider.map(|one| one.driver.as_str()),
            model: selection.as_ref().map(|one| one.model.as_str()),
        };
        copy::prompt_link(&self.origin, &words, context)
    }

    /// "Copy prompt link" under a sent message: a new thread with the same words.
    pub(crate) fn copy_prompt_link_of(&mut self, words: &str, tx: &mut Tx) {
        let words = talia_native_client::quotes::labelled(words);
        if let Some(link) = copy::prompt_link(&self.origin, &words, PromptContext::default()) {
            tx.copy(link);
        }
    }

    /// "Thread ID", "Branch" or "Path" of "Copy other".
    pub(crate) fn copy_of_thread(&mut self, thread: &str, what: Copied, tx: &mut Tx) {
        let done = match what {
            Copied::Link => "Link copied",
            Copied::ThreadId => "Thread ID copied",
            Copied::Branch => "Branch copied",
            Copied::Path => "Path copied",
        };
        if let Some(text) = self.copied(thread, what) {
            tx.copy(text.clone());
            self.copied_reference(done, &text);
        }
    }
}

/// A call that was sent and not answered may well have been done.
pub(super) fn why(refusal: &Refusal) -> String {
    if refusal.tag == NOT_REACHED && !refusal.never_sent() {
        "No answer came; it may have been done".to_owned()
    } else {
        refusal.text.clone()
    }
}
