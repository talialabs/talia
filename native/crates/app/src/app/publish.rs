//! Publishing the open folder as a repository: the dialog's form, the two questions it asks and the
//! one request that makes the repository.

use std::collections::HashMap;
use std::time::Duration;

use rune::TextEdit;
use serde_json::json;
use talia_native_client::commits::refusal_words;
use talia_native_client::publish::{self, Found, Published, Request};
use talia_native_client::{Call, NOT_REACHED};

use super::Main;
use super::notices::Notice;

/// Making a repository and pushing a branch to it can take long.
const PUBLISHES_WITHIN: Duration = Duration::from_secs(600);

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

pub struct Dialog {
    /// The folder it was opened for.
    pub(crate) cwd: String,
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
    /// By folder: what is being published keeps being so when the dialog is closed.
    pending: HashMap<String, Pending>,
    tries: u64,
}

impl State {
    /// What a replaced connection had on its way; its answers will never come.
    pub(crate) fn lost(&self) -> Vec<String> {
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
    /// Whether the open folder is a repository with no place to push to.
    #[must_use]
    pub fn can_publish(&self) -> bool {
        self.git()
            .is_some_and(|status| status.is_repo && !status.has_primary_remote)
    }

    pub fn open_publish_dialog(&mut self) {
        self.commits.menu = false;
        let Some(cwd) = self.git_cwd().map(str::to_owned) else {
            return;
        };
        self.publish.tries += 1;
        let opening = self.publish.tries;
        self.publish.dialog = Some(Dialog {
            cwd,
            chosen: None,
            owner: TextEdit::new(String::new()),
            owner_typed: false,
            name: TextEdit::new(String::new()),
            remote: TextEdit::new("origin".to_owned()),
            private: true,
            ssh: true,
            advanced: false,
            hosts: None,
            address: None,
            error: None,
            result: None,
            opening,
        });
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

    /// The dialog, while the folder it was opened for is the one shown.
    #[must_use]
    pub fn publish_dialog(&self) -> Option<&Dialog> {
        let dialog = self.publish.dialog.as_ref()?;
        (self.git_cwd() == Some(dialog.cwd.as_str())).then_some(dialog)
    }

    /// `owner/name` of what is being published from the dialog's folder.
    #[must_use]
    pub fn publishing(&self) -> Option<&str> {
        let cwd = &self.publish_dialog()?.cwd;
        Some(self.publish.pending.get(cwd)?.repository.as_str())
    }

    /// The hosts the settings offer.
    #[must_use]
    pub fn publish_offered(&self) -> Vec<publish::Host> {
        let config = self.server_config().value();
        publish::HOSTS
            .into_iter()
            .filter(|host| publish::offered(config, host.kind))
            .collect()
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

    /// Fills in the signed-in account and asks the checkout for the host's address where the app
    /// has none.
    fn publish_settle(&mut self) {
        let host = self.publish_host();
        let account = self
            .found_host(host.kind)
            .and_then(|one| one.account.clone());
        let fixed = publish::fixed_address(host.kind, None).is_some();
        let ready = self.publish_not_ready(host.kind).is_none();
        let Some(dialog) = &mut self.publish.dialog else {
            return;
        };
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
        let repository = payload["repository"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        self.publish.tries += 1;
        let number = self.publish.tries;
        let pending = Pending {
            number,
            repository: repository.clone(),
        };
        self.publish.pending.insert(cwd.clone(), pending);
        let call = Call::change(publish::PUBLISH, payload).within(PUBLISHES_WITHIN);
        self.call(call, move |main, answer| {
            if main.publish.pending.get(&cwd).map(|one| one.number) != Some(number) {
                return;
            }
            main.publish.pending.remove(&cwd);
            let said = match answer {
                Ok(answer) => serde_json::from_value::<Published>(answer).map_err(|_| {
                    format!(
                        "The server's answer was not understood; {repository} may have been \
                         created."
                    )
                }),
                Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                    Err(may_have(&repository))
                }
                Err(refusal) => Err(Some(refusal_words(&refusal))
                    .filter(|words| !words.is_empty())
                    .unwrap_or_else(|| "An error occurred.".to_owned())),
            };
            main.published(&cwd, &repository, said);
            let call = Call::read("vcs.refreshStatus", json!({ "cwd": cwd }));
            // What it finds arrives on the status' stream.
            main.call(call, |_, _| {});
        });
    }

    /// Says the outcome in the dialog where it is shown for that folder, else as a notice.
    fn published(&mut self, cwd: &str, repository: &str, said: Result<Published, String>) {
        // The dialog is drawn for the pane with the keyboard, which need not be the one that asked.
        let shown = self.panes().into_iter().any(|pane| {
            let there = |main: &Self| main.publish_dialog().is_some_and(|one| one.cwd == cwd);
            self.has_keyboard(pane) && self.with_pane(pane, there) == Some(true)
        });
        let dialog = self.publish.dialog.as_mut().filter(|_| shown);
        match (dialog, said) {
            (Some(dialog), Ok(published)) => dialog.result = Some(published),
            (Some(dialog), Err(why)) => dialog.error = Some(why),
            (None, Ok(published)) => {
                let name = &published.repository.name_with_owner;
                let words = format!("{name}: {}", published.words());
                self.notify(Notice::success(published.title()).text(words));
            }
            (None, Err(why)) => {
                let title = format!("Publishing {repository} failed");
                self.notify(Notice::error(title).text(why));
            }
        }
    }

    /// A connection was replaced while something was being published over it.
    pub(crate) fn publish_lost(&mut self, repositories: Vec<String>) {
        for repository in repositories {
            let title = format!("Publishing {repository}");
            self.notify(Notice::warning(title).text(may_have(&repository)));
        }
    }
}
