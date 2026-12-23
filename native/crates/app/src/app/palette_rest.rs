//! What the palette's entries for the open thread do: copying what is in front, and restarting the
//! agent's session.

use serde_json::json;
use talia_native_client::forks::lineage;
use talia_native_client::palette_rest::{self as copy, Shown, Target};
use talia_native_client::thread_pulls;
use talia_native_client::threads::actions::thread_link;
use talia_native_client::{Call, NOT_REACHED};

use super::notices::Notice;
use super::right::Surface;
use super::*;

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

    /// The thread's own link, where the first row copies something else (`Copy link` of the menu).
    #[must_use]
    pub(super) fn own_link(&self, reference: Option<&Target>) -> Option<Target> {
        let own = copy::thread(&self.link_of(self.thread_in_front()?)?);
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
                // A call that was sent and not answered may well have been done.
                let why = if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                    "No answer came; it may have been done".to_owned()
                } else {
                    refusal.text.clone()
                };
                main.notify(Notice::error("Could not restart agent session").text(why));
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
}
