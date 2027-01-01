//! Publishing the open folder as a repository: the dialog's form, the two questions it asks and the
//! one request that makes the repository.

use std::collections::HashMap;
use std::time::Duration;

use rune::TextEdit;
use serde_json::json;
use talia_native_client::catalog;
use talia_native_client::commits::{Stacked, refusal_words};
use talia_native_client::publish::{self, Found, Published, Request};
use talia_native_client::starts;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::Main;
use super::notices::Notice;
use super::settings::Page;

/// Making a repository and pushing a branch to it can take long.
pub(super) const PUBLISHES_WITHIN: Duration = Duration::from_secs(600);

/// The fields of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Owner,
    Name,
    Remote,
}

/// A request on its way.
struct Pending {
    number: u64,
    /// `owner/name`.
    repository: String,
}

/// What the remote is called unless another name is typed.
const ORIGIN: &str = "origin";

pub struct Dialog {
    /// The folder it was opened for.
    pub(crate) cwd: String,
    /// Whether the branch has a commit, once the server has listed the branches.
    commits: Option<bool>,
    /// The host the fields were last filled in for.
    settled: Option<&'static str>,
    chosen: Option<&'static str>,
    pub(crate) owner: TextEdit,
    owner_typed: bool,
    pub(crate) name: TextEdit,
    pub(crate) remote: TextEdit,
    pub(crate) private: bool,
    pub(crate) ssh: bool,
    pub(crate) advanced: bool,
    /// None while the server is asked.
    hosts: Option<Result<Vec<Found>, String>>,
    /// The host's kind the checkout was asked about, and what it said once it has.
    address: Option<(&'static str, Option<Option<String>>)>,
    pub(crate) error: Option<String>,
    pub(crate) result: Option<Published>,
    /// Which opening of the dialog this is.
    opening: u64,
}

#[derive(Default)]
pub struct State {
    pub(crate) dialog: Option<Dialog>,
    /// The dialog that was left to set up a host: what was typed is there again when it opens.
    left: Option<Dialog>,
    /// By repository (the project's folder, also for its worktrees): what is being published
    /// keeps being so when the dialog is closed, and is asked for once.
    pending: HashMap<String, Pending>,
    /// By repository: the message that offers to try a new project's publishing again.
    retries: HashMap<String, u64>,
    /// Whether the session may publish, once it has said.
    may: Option<bool>,
    tries: u64,
}

impl State {
    /// What a replaced connection had on its way; its answers will never come.
    pub fn lost(&self) -> Vec<String> {
        self.pending
            .values()
            .map(|one| one.repository.clone())
            .collect()
    }
}

fn may_have(repository: &str) -> String {
    format!(
        "No answer came; the repository {repository} may have been created. Look on the host \
         before publishing again."
    )
}

impl Main {
    /// Whether the open folder is a repository with no place to push to, and this session may
    /// make one.
    #[must_use]
    pub fn can_publish(&self) -> bool {
        self.publish.may != Some(false) && self.unpublished()
    }

    fn unpublished(&self) -> bool {
        self.git()
            .is_some_and(|status| status.is_repo && !status.has_primary_remote)
    }

    /// The dialog's folder has got a place to push to since it was opened.
    #[must_use]
    pub fn publish_overtaken(&self) -> bool {
        self.publish_dialog()
            .is_some_and(|one| one.result.is_none())
            && self.publishing().is_none()
            && self.git().is_some_and(|status| status.has_primary_remote)
    }

    /// The branch that publishing pushes; none for a detached head.
    #[must_use]
    pub fn publish_branch(&self) -> Option<&str> {
        self.git()?.ref_name.as_deref()
    }

    /// Why the typed owner and name cannot be sent.
    #[must_use]
    pub fn publish_bad_place(&self) -> Option<&'static str> {
        let dialog = self.publish_dialog()?;
        let host = self.publish_host();
        publish::bad_place(host.kind, &dialog.owner.text, &dialog.name.text)
    }

    /// Asks what this session may do; a check that failed leaves the server to refuse.
    pub(super) fn check_publish_session(&mut self) {
        self.with_session(|main, session| {
            main.publish.may = session.as_ref().map(publish::may_publish);
        });
    }

    /// What one repository's publishing is kept under: the project's folder where `cwd` is the
    /// open thread's, since a worktree of it is the same repository.
    pub(super) fn publish_key(&self, cwd: &str) -> String {
        let row = self.thread_row().filter(|row| row.cwd == cwd);
        let root = row.map(|row| row.root.as_str());
        root.filter(|root| !root.is_empty())
            .unwrap_or(cwd)
            .to_owned()
    }

    /// Whether the open folder's repository is being published.
    #[must_use]
    pub(super) fn publish_busy(&self) -> bool {
        let cwd = self.git_cwd();
        cwd.is_some_and(|cwd| self.publish.pending.contains_key(&self.publish_key(cwd)))
    }

    /// Marks a repository as being published; none while it already is.
    pub(super) fn publish_begin(&mut self, key: &str, repository: &str) -> Option<u64> {
        if self.publish.pending.contains_key(key) {
            return None;
        }
        self.publish.tries += 1;
        let number = self.publish.tries;
        let pending = Pending {
            number,
            repository: repository.to_owned(),
        };
        self.publish.pending.insert(key.to_owned(), pending);
        Some(number)
    }

    /// The answer of that try came; false for one that nobody waits for any more.
    pub(super) fn publish_end(&mut self, key: &str, number: u64) -> bool {
        if self.publish.pending.get(key).map(|one| one.number) != Some(number) {
            return false;
        }
        self.publish.pending.remove(key);
        true
    }

    pub(super) fn publish_retry_offered(&mut self, key: &str, notice: u64) {
        if let Some(old) = self.publish.retries.insert(key.to_owned(), notice) {
            self.dismiss_notice(old);
        }
    }

    /// The repository is made: what offers to make it again goes.
    pub(super) fn publish_made(&mut self, key: &str) {
        if let Some(notice) = self.publish.retries.remove(key) {
            self.dismiss_notice(notice);
        }
    }

    pub fn open_publish_dialog(&mut self) {
        self.commits.menu = false;
        let Some(cwd) = self.git_cwd().map(str::to_owned) else {
            return;
        };
        let refs = Call::read("vcs.listRefs", starts::list_refs(&cwd, "", None));
        self.publish.tries += 1;
        let opening = self.publish.tries;
        self.publish.dialog = Some(Dialog {
            cwd,
            commits: None,
            settled: None,
            chosen: None,
            owner: TextEdit::new(String::new()),
            owner_typed: false,
            name: TextEdit::new(String::new()),
            remote: TextEdit::new(ORIGIN.to_owned()),
            private: true,
            ssh: true,
            advanced: false,
            hosts: None,
            address: None,
            error: None,
            result: None,
            opening,
        });
        self.publish_take_up();
        self.call(refs, move |main, answer| {
            let dialog = main.publish.dialog.as_mut();
            if let Some(dialog) = dialog.filter(|one| one.opening == opening) {
                dialog.commits = answer
                    .ok()
                    .map(|answer| catalog::branches(&answer).iter().any(|one| one.current));
            }
        });
        self.publish_discover(opening);
    }

    /// What was typed before a host was set up, for the same folder. Who can see the repository is
    /// chosen anew.
    fn publish_take_up(&mut self) {
        let Some(dialog) = &mut self.publish.dialog else {
            return;
        };
        if let Some(left) = self.publish.left.take_if(|left| left.cwd == dialog.cwd) {
            dialog.settled = left.settled;
            dialog.chosen = left.chosen;
            dialog.owner = left.owner;
            dialog.owner_typed = left.owner_typed;
            dialog.name = left.name;
            dialog.remote = left.remote;
            dialog.ssh = left.ssh;
            dialog.advanced = left.advanced;
        }
    }

    /// Asks the server which hosts are ready.
    fn publish_discover(&mut self, opening: u64) {
        let call = Call::read(publish::DISCOVER, json!({}));
        self.call(call, move |main, answer| {
            let dialog = main.publish.dialog.as_mut();
            let Some(dialog) = dialog.filter(|one| one.opening == opening) else {
                return;
            };
            dialog.hosts = Some(match answer {
                Ok(answer) => publish::discovered(&answer),
                Err(refusal) => Err(refusal_words(&refusal)),
            });
            main.publish_settle();
        });
    }

    pub fn close_publish_dialog(&mut self) {
        self.publish.dialog = None;
    }

    /// Whether the fields of the dialog say only what they were filled in with.
    #[must_use]
    pub fn publish_is_untouched(&self) -> bool {
        let account = self.found_host(self.publish_host().kind);
        let account = account.and_then(|one| one.account.as_deref());
        self.publish.dialog.as_ref().is_some_and(|dialog| {
            dialog.owner.text == account.unwrap_or_default()
                && dialog.name.text.is_empty()
                && dialog.remote.text == ORIGIN
        })
    }

    /// The dialog, while the folder it was opened for is the one shown.
    #[must_use]
    pub fn publish_dialog(&self) -> Option<&Dialog> {
        let dialog = self.publish.dialog.as_ref()?;
        (self.git_cwd() == Some(dialog.cwd.as_str())).then_some(dialog)
    }

    /// `owner/name` of what is being published from the dialog's folder.
    #[must_use]
    pub fn publishing(&self) -> Option<&str> {
        let key = self.publish_key(&self.publish_dialog()?.cwd);
        Some(self.publish.pending.get(&key)?.repository.as_str())
    }

    /// The hosts the settings offer.
    #[must_use]
    pub fn publish_offered(&self) -> Vec<publish::Host> {
        let config = self.server_config().value();
        let mut hosts: Vec<publish::Host> = { publish::HOSTS.into_iter() }
            .filter(|host| publish::offered(config, host.kind))
            .collect();
        // The ready ones first, each part by name.
        hosts.sort_by_key(|host| (self.publish_not_ready(host.kind).is_some(), host.label));
        hosts
    }

    fn found_host(&self, kind: &str) -> Option<&Found> {
        let hosts = self
            .publish
            .dialog
            .as_ref()?
            .hosts
            .as_ref()?
            .as_ref()
            .ok()?;
        hosts.iter().find(|found| found.kind == kind)
    }

    /// Why a host cannot be chosen; none when it can.
    #[must_use]
    pub fn publish_not_ready(&self, kind: &str) -> Option<String> {
        match self.publish.dialog.as_ref()?.hosts.as_ref() {
            None => Some("Asking the server which hosts are ready...".to_owned()),
            Some(Err(why)) => Some(why.clone()),
            Some(Ok(_)) => publish::not_ready(self.found_host(kind)),
        }
    }

    /// Whether a host that is not ready can be pressed ([`Main::publish_set_up`]): once the server
    /// has answered, and while nothing is on its way.
    #[must_use]
    pub fn publish_sets_up(&self) -> bool {
        let answered = { self.publish.dialog.as_ref() }.is_some_and(|one| one.hosts.is_some());
        answered && self.publishing().is_none()
    }

    /// The server was asked which hosts are ready, and did not say.
    #[must_use]
    pub fn publish_unchecked(&self) -> bool {
        let hosts = { self.publish.dialog.as_ref() }.and_then(|one| one.hosts.as_ref());
        matches!(hosts, Some(Err(_)))
    }

    /// On the card of a host that cannot be chosen.
    #[must_use]
    pub fn publish_host_state(&self) -> Option<&'static str> {
        match self.publish.dialog.as_ref()?.hosts.as_ref() {
            None => Some("Checking\u{2026}"),
            Some(Ok(_)) => Some("Setup required"),
            Some(Err(_)) => Some("Could not check. Try again"),
        }
    }

    /// A press on a host that is not ready: where it is set up, or the server is asked again when it
    /// could not say. What was typed stays.
    pub fn publish_set_up(&mut self) {
        if !self.publish_sets_up() {
            return;
        }
        let Some(dialog) = &mut self.publish.dialog else {
            return;
        };
        if matches!(dialog.hosts, Some(Err(_))) {
            dialog.hosts = None;
            let opening = dialog.opening;
            self.publish_discover(opening);
            return;
        }
        self.publish.left = self.publish.dialog.take();
        self.open_settings(Page::SourceControl);
    }

    /// The host the form is for: the chosen one while it is ready, else the first that is.
    #[must_use]
    pub fn publish_host(&self) -> publish::Host {
        let offered = self.publish_offered();
        let chosen = self.publish.dialog.as_ref().and_then(|one| one.chosen);
        let chosen = chosen.filter(|kind| offered.iter().any(|host| host.kind == *kind));
        let ready = |kind: &&str| self.publish_not_ready(kind).is_none();
        let kind = chosen
            .filter(ready)
            .or_else(|| offered.iter().map(|host| host.kind).find(ready))
            .or(chosen);
        publish::of(kind.unwrap_or(publish::HOSTS[0].kind))
    }

    /// Where the repository would be, when that is known.
    #[must_use]
    pub fn publish_address(&self) -> Option<String> {
        let host = self.publish_host();
        let signed_in = self
            .found_host(host.kind)
            .and_then(|one| one.address.as_deref());
        publish::fixed_address(host.kind, signed_in).or_else(|| {
            let (kind, said) = self.publish.dialog.as_ref()?.address.as_ref()?;
            said.clone().flatten().filter(|_| *kind == host.kind)
        })
    }

    /// The host `glab` is signed in to, where the place of a new repository is not known. It is
    /// only the first of its logins, so it says nothing about that place.
    #[must_use]
    pub fn publish_signed_in(&self) -> Option<&str> {
        let host = self.publish_host();
        if host.kind != "gitlab" || self.publish_address().is_some() {
            return None;
        }
        self.found_host(host.kind)?.address.as_deref()
    }

    /// Whether publishing has a commit to push; an unborn branch is in no list of branches.
    #[must_use]
    pub fn publish_has_commits(&self) -> bool {
        { self.publish_dialog() }.is_some_and(|one| one.commits != Some(false))
    }

    /// Fills in the signed-in account and asks the checkout for the host's address where the app
    /// has none.
    pub(super) fn publish_settle(&mut self) {
        let host = self.publish_host();
        let account = self
            .found_host(host.kind)
            .and_then(|one| one.account.clone());
        let fixed = publish::fixed_address(host.kind, None).is_some();
        let ready = self.publish_not_ready(host.kind).is_none();
        let Some(dialog) = &mut self.publish.dialog else {
            return;
        };
        // What was typed for another host, which may have been turned off, is not for this one.
        if dialog
            .settled
            .replace(host.kind)
            .is_some_and(|kind| kind != host.kind)
        {
            dialog.owner_typed = false;
            dialog.error = None;
        }
        if !dialog.owner_typed {
            let account = account.unwrap_or_default();
            if dialog.owner.text != account {
                dialog.owner = TextEdit::new(account);
            }
        }
        if fixed || !ready || matches!(&dialog.address, Some((kind, _)) if *kind == host.kind) {
            return;
        }
        dialog.address = Some((host.kind, None));
        let opening = dialog.opening;
        let payload = json!({ "cwd": dialog.cwd, "provider": host.kind });
        let call = Call::read(publish::PUBLISH_HOST, payload);
        self.call(call, move |main, answer| {
            let dialog = main.publish.dialog.as_mut();
            let Some(dialog) = dialog.filter(|one| one.opening == opening) else {
                return;
            };
            if let Some((kind, said)) = &mut dialog.address
                && *kind == host.kind
            {
                let address = answer.ok().and_then(|answer| {
                    let address = answer["host"].as_str()?;
                    Some(address.to_owned())
                });
                *said = Some(address);
            }
        });
    }

    pub fn publish_choose(&mut self, kind: &'static str) {
        if self.publishing().is_some() || self.publish_not_ready(kind).is_some() {
            return;
        }
        if let Some(dialog) = &mut self.publish.dialog {
            dialog.chosen = Some(kind);
            dialog.owner_typed = false;
            dialog.error = None;
        }
        self.publish_settle();
    }

    /// A field was typed in.
    pub fn publish_typed(&mut self, field: Field) {
        if let Some(dialog) = &mut self.publish.dialog {
            dialog.owner_typed |= field == Field::Owner;
            dialog.error = None;
        }
    }

    pub fn publish_private(&mut self, private: bool) {
        if self.publishing().is_some() {
            return;
        }
        if let Some(dialog) = &mut self.publish.dialog {
            dialog.private = private;
        }
    }

    pub fn publish_ssh(&mut self, ssh: bool) {
        if self.publishing().is_some() {
            return;
        }
        if let Some(dialog) = &mut self.publish.dialog {
            dialog.ssh = ssh;
        }
    }

    pub fn publish_advanced(&mut self) {
        if let Some(dialog) = &mut self.publish.dialog {
            dialog.advanced = !dialog.advanced;
        }
    }

    /// What a press of "Publish" would send; none while it may not be pressed.
    #[must_use]
    pub fn publish_request(&self) -> Option<serde_json::Value> {
        let dialog = self.publish_dialog()?;
        let host = self.publish_host();
        if self.publishing().is_some()
            || dialog.result.is_some()
            || !self.can_publish()
            || self.publish_branch().is_none()
            || self.publish_not_ready(host.kind).is_some()
            || !self.publish_offered().contains(&host)
        {
            return None;
        }
        // The place is said before the press, so a press waits for the checkout's answer.
        let asked = dialog
            .address
            .as_ref()
            .filter(|(kind, _)| *kind == host.kind);
        if matches!(asked, Some((_, None))) {
            return None;
        }
        let expected = asked.and_then(|(_, said)| said.clone().flatten());
        Request {
            cwd: &dialog.cwd,
            kind: host.kind,
            owner: &dialog.owner.text,
            name: &dialog.name.text,
            private: dialog.private,
            expected_address: expected.as_deref(),
            remote: &dialog.remote.text,
            ssh: dialog.ssh,
        }
        .payload()
    }

    pub fn submit_publish(&mut self) {
        let Some(payload) = self.publish_request() else {
            return;
        };
        let Some(dialog) = &mut self.publish.dialog else {
            return;
        };
        dialog.error = None;
        let cwd = dialog.cwd.clone();
        // As the dialog says it, without the host that is sent for GitHub.
        let repository = format!("{}/{}", dialog.owner.text.trim(), dialog.name.text.trim());
        let key = self.publish_key(&cwd);
        let Some(number) = self.publish_begin(&key, &repository) else {
            return;
        };
        let call = Call::change(publish::PUBLISH, payload).within(PUBLISHES_WITHIN);
        self.call(call, move |main, answer| {
            if !main.publish_end(&key, number) {
                return;
            }
            let said = publish_said(answer, &repository);
            if said.is_ok() {
                main.publish_made(&key);
            }
            if !main.publish_show(&cwd, &said) {
                main.publish_told(&repository, said);
            }
            main.publish_reread(&cwd);
        });
    }

    pub(super) fn publish_reread(&mut self, cwd: &str) {
        let call = Call::read("vcs.refreshStatus", json!({ "cwd": cwd }));
        // What it finds arrives on the status' stream.
        self.call(call, |_, _| {});
    }

    /// Whether the dialog of this folder is on the screen.
    fn publish_shows(&self, cwd: &str) -> bool {
        // The dialog is drawn for the pane with the keyboard, which need not be the one that asked.
        self.panes().into_iter().any(|pane| {
            let there = |main: &Self| main.publish_dialog().is_some_and(|one| one.cwd == cwd);
            self.has_keyboard(pane) && self.with_pane(pane, there) == Some(true)
        })
    }

    /// Puts the answer for a dialog that is shown into it; false where none is.
    pub(super) fn publish_show(&mut self, cwd: &str, said: &Result<Published, String>) -> bool {
        if !self.publish_shows(cwd) {
            return false;
        }
        if let Some(dialog) = &mut self.publish.dialog {
            match said {
                Ok(published) => dialog.result = Some(published.clone()),
                Err(why) => dialog.error = Some(why.clone()),
            }
        }
        true
    }

    /// Says the outcome where no dialog shows it.
    fn publish_told(&mut self, repository: &str, said: Result<Published, String>) {
        match said {
            Ok(published) => {
                let name = &published.repository.name_with_owner;
                let words = format!("{name}: {}", published.words());
                self.notify(Notice::success(published.title()).text(words));
            }
            Err(why) => {
                let title = format!("Publishing {repository} failed");
                self.notify(Notice::error(title).text(why));
            }
        }
    }

    /// "Push", once the folder has a place to push to.
    pub fn publish_push(&mut self) {
        self.close_publish_dialog();
        self.run_git(Stacked::Push);
    }

    /// A connection was replaced while something was being published over it.
    pub fn publish_lost(&mut self, repositories: Vec<String>) {
        for repository in repositories {
            let title = format!("Publishing {repository}");
            self.notify(Notice::warning(title).text(may_have(&repository)));
        }
    }
}

/// The outcome of one request, in words where it is not a repository.
pub(super) fn publish_said(
    answer: Result<serde_json::Value, Refusal>,
    repository: &str,
) -> Result<Published, String> {
    match answer {
        Ok(answer) => serde_json::from_value::<Published>(answer).map_err(|_| {
            format!("The server's answer was not understood; {repository} may have been created.")
        }),
        Err(refusal) if refusal.never_sent() => Err(refusal_words(&refusal)),
        Err(refusal) if refusal.tag == NOT_REACHED => Err(may_have(repository)),
        Err(refusal) => Err(publish::after_refusal(
            &refusal.tag,
            &refusal_words(&refusal),
            repository,
        )),
    }
}
