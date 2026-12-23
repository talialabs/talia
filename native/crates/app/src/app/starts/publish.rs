//! A repository that is already there, published from the Git menu (`GitActionsControl.tsx`).

use std::collections::HashSet;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::NOT_REACHED;
use talia_native_client::starts::projects::{self, Host};
use talia_native_client::starts::publish::{self, Published, Request};

use crate::app::Main;
use crate::app::notices::Notice;

#[derive(Default)]
pub struct State {
    pub dialog: Option<Dialog>,
    /// The folders whose publish has no answer yet.
    running: HashSet<String>,
    /// How many dialogs there were: an answer for a closed one does not reach the next.
    opened: u64,
}

pub struct Dialog {
    cwd: String,
    number: u64,
    /// The host that was picked, if one was.
    picked: Option<&'static str>,
    pub owner: TextEdit,
    /// The owner was typed, so the signed-in account does not replace it.
    pub owner_typed: bool,
    pub name: TextEdit,
    pub public: bool,
    pub https: bool,
    pub advanced: bool,
    pub remote: TextEdit,
    /// The machine name the folder gives a host that has no fixed one: none while it is asked.
    asked: Option<(&'static str, Option<Option<String>>)>,
    pub error: Option<Failure>,
    pub done: Option<Published>,
}

/// Why the dialog has not finished.
#[derive(Clone)]
pub struct Failure {
    pub title: &'static str,
    pub why: String,
}

/// What the dialog shows of its host.
pub struct Shown {
    pub host: &'static Host,
    pub ready: bool,
    /// The machine name in front of the path, where one is known.
    pub machine: Option<String>,
    /// The request runs.
    pub running: bool,
    /// "Publish" can be pressed.
    pub can: bool,
}

impl Main {
    /// The open thread's folder is a repository with no `origin`.
    #[must_use]
    pub fn can_publish(&self) -> bool {
        let status = self.git();
        status.is_some_and(|status| status.is_repo && !status.has_primary_remote)
    }

    /// The folder's publish has no answer yet, so nothing else changes it.
    #[must_use]
    pub(crate) fn publishing_in(&self, cwd: &str) -> bool {
        self.starts.publishing.running.contains(cwd)
    }

    /// Opens the dialog for the open thread's folder.
    pub fn open_publish(&mut self) {
        self.commits.menu = false;
        if !self.can_publish() {
            return;
        }
        let Some(cwd) = self.status_folder().map(str::to_owned) else {
            return;
        };
        let state = &mut self.starts.publishing;
        state.opened += 1;
        state.dialog = Some(Dialog {
            cwd,
            number: state.opened,
            picked: None,
            owner: TextEdit::new(""),
            owner_typed: false,
            name: TextEdit::new(""),
            public: false,
            https: false,
            advanced: false,
            remote: TextEdit::new("origin"),
            asked: None,
            error: None,
            done: None,
        });
        self.settle_publish();
        self.call(projects::discovery(), |main, answer| {
            match answer {
                Ok(answer) => main.starts.making.hosts = Some(answer),
                Err(refusal) => {
                    if let Some(dialog) = &mut main.starts.publishing.dialog {
                        dialog.error = Some(Failure {
                            title: "Code hosts could not be read",
                            why: refusal.text,
                        });
                    }
                }
            }
            main.settle_publish();
        });
    }

    /// The open dialog while its form can be changed: not during its publish, so that what it
    /// says is what was sent.
    pub fn publish_form(&mut self) -> Option<&mut Dialog> {
        let state = &mut self.starts.publishing;
        let dialog = state.dialog.as_mut();
        dialog.filter(|dialog| !state.running.contains(&dialog.cwd))
    }

    pub fn close_publish(&mut self) {
        self.starts.publishing.dialog = None;
    }

    #[must_use]
    pub fn publish_shown(&self) -> Option<Shown> {
        let state = &self.starts.publishing;
        let dialog = state.dialog.as_ref()?;
        let settings = &self.server_config().value()["settings"];
        let discovery = self.starts.making.hosts.as_ref();
        let none = Value::Null;
        let hosts = discovery.unwrap_or(&none);
        let host = publish::chosen(hosts, settings, dialog.picked);
        let ready = publish::not_ready(hosts, host).is_none();
        let fixed = publish::fixed_host(hosts, host);
        let asked = dialog.asked.as_ref().filter(|(kind, _)| *kind == host.kind);
        let waits = fixed.is_none() && asked.is_none_or(|(_, answer)| answer.is_none());
        let machine = fixed.or_else(|| asked.and_then(|(_, answer)| answer.clone().flatten()));
        let running = state.running.contains(&dialog.cwd);
        let filled = !dialog.owner.text.trim().is_empty() && !dialog.name.text.trim().is_empty();
        // After a push that failed the repository is made and is the folder's `origin`: the Git
        // menu pushes, and another press here would make a second one.
        let has_remote = self.status_folder() == Some(dialog.cwd.as_str())
            && self.git().is_some_and(|status| status.has_primary_remote);
        Some(Shown {
            host,
            ready,
            machine,
            running,
            can: ready && !waits && !running && filled && !has_remote,
        })
    }

    /// Fills in what the hosts and the chosen one say: the owner, and the machine name.
    fn settle_publish(&mut self) {
        let Some(shown) = self.publish_shown() else {
            return;
        };
        let Some(hosts) = &self.starts.making.hosts else {
            return;
        };
        let account = publish::account(hosts, shown.host).map(str::to_owned);
        let ask = publish::fixed_host(hosts, shown.host).is_none() && shown.ready;
        let Some(dialog) = &mut self.starts.publishing.dialog else {
            return;
        };
        let account = account.unwrap_or_default();
        if !dialog.owner_typed && dialog.owner.text != account {
            dialog.owner = TextEdit::new(&account);
        }
        let asked = dialog.asked.as_ref().map(|(kind, _)| *kind);
        if !ask || asked == Some(shown.host.kind) {
            return;
        }
        let kind = shown.host.kind;
        dialog.asked = Some((kind, None));
        let (number, cwd) = (dialog.number, dialog.cwd.clone());
        self.call(publish::host_call(&cwd, shown.host), move |main, answer| {
            let dialog = main.starts.publishing.dialog.as_mut();
            let Some(dialog) = dialog.filter(|dialog| dialog.number == number) else {
                return;
            };
            if let Some((asked, found)) = &mut dialog.asked
                && *asked == kind
            {
                // With no answer the server decides, as with a host that names none.
                let name = answer.ok().and_then(|answer| {
                    let name = answer["host"].as_str();
                    name.map(str::to_owned)
                });
                *found = Some(name);
            }
        });
    }

    /// Picks a host's tile. One that is not set up says what is missing.
    pub fn publish_on(&mut self, host: &'static Host) {
        let none = Value::Null;
        let hosts = self.starts.making.hosts.as_ref().unwrap_or(&none);
        if let Some(why) = publish::not_ready(hosts, host) {
            let title = format!("{} is not set up", host.label);
            self.notify(Notice::warning(title).text(why));
            return;
        }
        let Some(dialog) = self.publish_form() else {
            return;
        };
        dialog.picked = Some(host.kind);
        dialog.owner_typed = false;
        self.settle_publish();
    }

    /// Makes the repository and pushes the branch, once.
    pub fn publish_repository(&mut self) {
        let Some(shown) = self.publish_shown().filter(|shown| shown.can) else {
            return;
        };
        let state = &mut self.starts.publishing;
        let Some(dialog) = &mut state.dialog else {
            return;
        };
        // What the folder said of a host's name; a fixed one needs no check.
        let expected = dialog.asked.as_ref().and_then(|(kind, answer)| {
            let answer = (*kind == shown.host.kind).then(|| answer.clone())?;
            answer.flatten()
        });
        let call = publish::publish(&Request {
            cwd: &dialog.cwd,
            host: shown.host.kind,
            owner: &dialog.owner.text,
            repository: &dialog.name.text,
            public: dialog.public,
            expected_host: expected.as_deref(),
            remote: &dialog.remote.text,
            https: dialog.https,
        });
        dialog.error = None;
        let (number, cwd, host) = (dialog.number, dialog.cwd.clone(), shown.host);
        state.running.insert(cwd.clone());
        self.call(call, move |main, answer| {
            main.starts.publishing.running.remove(&cwd);
            // A lost answer is no refusal: the repository may be there.
            let lost = matches!(&answer, Err(refusal)
                if refusal.tag == NOT_REACHED && !refusal.never_sent());
            let answer = answer.map_err(|refusal| refusal.text).and_then(|answer| {
                let none = "The server's answer names no repository.".to_owned();
                Published::read(&answer, host).ok_or(none)
            });
            let answer = answer.map_err(|why| {
                if !lost {
                    let title = "Publish failed";
                    return Failure { title, why };
                }
                Failure {
                    title: "No answer from the server",
                    why: format!(
                        "The server did not answer. The repository may have been created: \
                         check {} before you publish again.",
                        host.label
                    ),
                }
            });
            let dialog = main.starts.publishing.dialog.as_mut();
            if let Some(dialog) = dialog.filter(|dialog| dialog.number == number) {
                match answer {
                    Ok(done) => dialog.done = Some(done),
                    Err(failure) => dialog.error = Some(failure),
                }
                return;
            }
            // The dialog was closed: the outcome is still the person's business.
            main.notify(match answer {
                Ok(done) => Notice::success(done.title()).text(done.name),
                Err(failure) => {
                    let title = if lost {
                        format!("No answer while publishing to {}", host.label)
                    } else {
                        format!("Could not publish to {}", host.label)
                    };
                    Notice::error(title).text(failure.why)
                }
            });
        });
    }
}
