//! What agents may do without asking, on several machines (`defaultRuntimeMode`; upstream's
//! `useScopedSettings`, which tells every environment that is there and says nothing). Unlike the
//! other settings of `everywhere.rs`, a machine gets it only when the page named it since it
//! opened, and only the value that the page shows: never what holds for all projects there.

use serde_json::Value;
use talia_native_client::everywhere::{Change, Varied};
use talia_native_client::preferences;
use talia_native_client::project_setup::ACCESS;

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};
use crate::preferences_view::listed;

const SUBJECT: &str = "Default permissions";
const AWAY: &str = "It is not connected.";
const NOT_SAME: &str = "Something else holds for all projects there, so the project keeps its own \
                        permissions. Pick that environment on the page Threads to reset it there.";

/// Another machine that the setting could be for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Machine {
    server: String,
    name: String,
    /// It can be told now.
    there: bool,
}

/// A change on its way to the machines that were named.
struct Sent {
    change: Change,
    project: Option<String>,
    to: Vec<Machine>,
}

/// What a server's screen knows of the machines that the open page is about.
#[derive(Default)]
pub(crate) struct State {
    /// The page and the project that this is of.
    of: Option<(Page, Option<String>)>,
    /// What this machine is called.
    machine: String,
    others: Vec<Machine>,
    /// The servers that were there when the page opened. No other gets anything: nobody may have
    /// read words that changed since.
    told: Vec<String>,
    outbox: Vec<Sent>,
}

impl State {
    fn gets(&self, one: &Machine) -> bool {
        one.there && self.told.contains(&one.server)
    }
}

/// Whether a change is one of what agents may do.
pub(super) fn is_access(change: &Change) -> bool {
    matches!(change, Change::Value { key, .. } | Change::Inherit { key } if key == ACCESS)
}

/// What holds for all projects of a server.
fn for_all(settings: &Value) -> Value {
    let held = preferences::effective(settings, None);
    let usual = talia_native_client::settings::DEFAULT_ACCESS;
    held[ACCESS].as_str().unwrap_or(usual).into()
}

impl App {
    /// Looks which machines the page of this server is about, and names them.
    pub(super) fn look_at_access(&mut self, about: &str) -> bool {
        let Some(subject) = self.server_screen(about) else {
            return false;
        };
        let page = subject
            .settings_page()
            .filter(|_| subject.shares_settings());
        let project = subject.shared_project().map(str::to_owned);
        let of = page.map(|page| (page, project.clone()));
        let machine = self.machine_name(about, subject);
        let machines: Vec<(String, String)> = match (&of, &project) {
            (None, _) => Vec::new(),
            (_, Some(project)) => { self.copies_of(about, project).into_iter() }
                .map(|one| (one.server, one.machine))
                .collect(),
            _ => { self.all_servers().into_iter() }
                .map(|id| {
                    let name = self.server_screen(&id);
                    let name = name.map_or_else(|| id.clone(), |one| self.machine_name(&id, one));
                    (id, name)
                })
                .collect(),
        };
        let others: Vec<Machine> = { machines.into_iter() }
            .filter(|(server, _)| server != about)
            .map(|(server, name)| Machine {
                there: (self.server_screen(&server)).is_some_and(Main::takes_settings),
                server,
                name,
            })
            .collect();
        let Some(main) = self.server_mut(about) else {
            return false;
        };
        let state = &mut main.access_copies;
        let opened = state.of != of;
        if opened {
            let there = others.iter().filter(|one| one.there);
            state.told = there.map(|one| one.server.clone()).collect();
        }
        let changed = opened || state.machine != machine || state.others != others;
        state.of = of;
        state.machine = machine;
        state.others = others;
        changed
    }

    /// Makes each change of the access on the machines that were named for it.
    pub(super) fn hand_out_access(&mut self) -> bool {
        let mut changed = false;
        for from in self.all_servers() {
            let Some(main) = self.server_mut(&from) else {
                continue;
            };
            let sent = std::mem::take(&mut main.access_copies.outbox);
            let here = for_all(&main.machine_settings());
            for Sent {
                change,
                project,
                to,
            } in sent
            {
                changed = true;
                let reached = self.others_with(&from, project.as_deref());
                for machine in to {
                    let found = reached.iter().find(|(id, _)| *id == machine.server);
                    if let Some((id, project)) = found
                        && let Some(main) = self.server_mut(id)
                    {
                        main.take_access(&change, project.as_deref(), &here);
                    } else if let Some(main) = self.main_mut() {
                        let title = format!("{SUBJECT} not saved on {}", machine.name);
                        main.notify(Notice::error(title).text(AWAY));
                    }
                }
            }
        }
        changed
    }
}

impl Main {
    /// Has the machines that the page names told of a change made here now.
    pub(super) fn share_access(&mut self, change: Change, project: Option<String>) {
        if !self.shares_settings() || !self.access_is_of_page() {
            return;
        }
        let state = &mut self.access_copies;
        let named = state.others.iter().filter(|one| state.gets(one));
        let to: Vec<Machine> = named.cloned().collect();
        if !to.is_empty() {
            state.outbox.push(Sent {
                change,
                project,
                to,
            });
        }
    }

    fn access_is_of_page(&self) -> bool {
        let of = self.access_copies.of.as_ref();
        of.is_some_and(|(page, project)| {
            Some(*page) == self.settings_page() && project.as_deref() == self.shared_project()
        })
    }

    /// Makes a change here that was made on the page of another machine, where `all` holds for all
    /// projects.
    fn take_access(&mut self, change: &Change, project: Option<&str>, all: &Value) {
        if let (Change::Inherit { .. }, Some(project)) = (change, project) {
            let settings = self.machine_settings();
            let own = preferences::overridden(&settings, project, ACCESS);
            let same = for_all(&settings) == *all;
            drop(settings);
            if !own {
                return;
            }
            // Another access than the page showed, and it may be a wider one.
            if !same {
                self.refuse_shared(format!("{SUBJECT} not reset"), NOT_SAME);
                return;
            }
        }
        self.send_shared(SUBJECT, change, project);
    }

    /// Which machines get the default permissions that are picked on the page, for beside them.
    /// None where no other is known.
    pub(crate) fn access_goes(&self) -> Option<String> {
        let state = &self.access_copies;
        if !self.access_is_of_page() || state.others.is_empty() {
            return None;
        }
        let named = |told: &dyn Fn(&Machine) -> bool| -> Vec<String> {
            let named = state.others.iter().filter(|one| told(one));
            named.map(|one| one.name.clone()).collect()
        };
        let mut names = vec![state.machine.clone()];
        names.extend(named(&|one| state.gets(one)));
        let mut said = match names.len() {
            1 => format!("Saved on {} only.", names[0]),
            _ => format!("Saved on {}.", listed(&names)),
        };
        let away = named(&|one| !one.there);
        if !away.is_empty() {
            said += &format!(" Not connected, so left out: {}.", listed(&away));
        }
        let late = named(&|one| one.there && !state.gets(one));
        if !late.is_empty() {
            said += &format!(
                " Not included when this opened, so left out: {}.",
                listed(&late)
            );
        }
        Some(said)
    }

    /// Whether "Use this everywhere" reaches a machine where the access is not what it is here.
    pub(crate) fn access_can_align(&self, varied: &Varied) -> bool {
        let state = &self.access_copies;
        let mut gets = state.others.iter().filter(|one| state.gets(one));
        gets.any(|one| varied.on.iter().any(|other| other.name == one.name))
    }

    /// What "Use this everywhere" gives: the value that is shown, for a project too, which without
    /// one of its own would take what holds for all projects there.
    pub(super) fn access_as_shown(&self, project: Option<&str>) -> Change {
        let held = preferences::effective(&self.machine_settings(), project);
        Change::value(ACCESS, for_all(&held))
    }
}
