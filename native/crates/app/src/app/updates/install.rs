//! Installing an agent's program on the server: which installations are followed, and what a press
//! does. Nothing here starts or removes anything by itself.
//!
//! An installation is followed while its page is shown, and while it runs, so that the server is
//! not restarted under it.

use talia_native_client::connection::State as Connection;
use talia_native_client::sign_in::Phase as SignIn;
use talia_native_client::time::Millis;
use talia_native_client::updates::{
    self as update,
    install::{self, Install, Kind, Phase, Shown, Subject},
};
use talia_native_client::{Call, Follow, News};

use super::READING;
use crate::app::Main;
use crate::app::settings::Page;

struct Followed {
    instance: String,
    number: u64,
    install: Option<Install>,
    /// The stream ended, and why.
    lost: Option<String>,
    /// The call under way, said in words.
    pending: Option<&'static str>,
    /// Why the last call did not work.
    error: Option<String>,
    /// It ran over a connection that is gone, and the new one has not said how it is.
    unheard: bool,
}

impl Followed {
    fn busy(&self) -> bool {
        self.pending.is_some() || self.unheard || self.install.as_ref().is_some_and(Install::active)
    }
}

#[derive(Default)]
pub struct State {
    followed: Vec<Followed>,
    /// The instances that a page other than the settings' providers shows.
    also: Vec<String>,
    /// The question before a removal, and since when it is there.
    removing: Option<(String, Millis)>,
}

impl State {
    fn of(&self, instance: &str) -> Option<&Followed> {
        self.followed.iter().find(|one| one.instance == instance)
    }

    fn of_mut(&mut self, instance: &str) -> Option<&mut Followed> {
        self.followed
            .iter_mut()
            .find(|one| one.instance == instance)
    }

    /// An installation runs there, or was just asked for.
    #[must_use]
    pub fn busy(&self, instance: &str) -> bool {
        self.of(instance).is_some_and(Followed::busy)
    }

    /// Its last installation is over and the program is there.
    #[must_use]
    pub fn succeeded(&self, instance: &str) -> bool {
        self.of(instance).is_some_and(|one| {
            let phase = one.install.as_ref().map(|state| state.phase);
            !one.busy()
                && one.error.is_none()
                && matches!(phase, Some(Phase::Succeeded | Phase::Idle))
        })
    }

    /// The instance that the question before a removal is about.
    #[must_use]
    pub fn removing(&self) -> Option<&str> {
        self.removing
            .as_ref()
            .map(|(instance, _)| instance.as_str())
    }
}

/// A provider's part about its program, as it is now.
pub struct Part {
    pub subject: Subject,
    pub shown: Shown,
    /// The session may not do any of it.
    pub read_only: bool,
    /// The call under way.
    pub pending: Option<&'static str>,
    pub error: Option<String>,
    /// The state is not received any more.
    pub lost: Option<String>,
    /// Nothing can be asked for now.
    pub off: bool,
    /// A sign-in or an update of the server runs: only a cancel is taken.
    pub held: bool,
    /// Why something cannot be pressed.
    pub why: Option<&'static str>,
}

impl Main {
    #[must_use]
    pub fn install_subject(&self, instance: &str) -> Option<Subject> {
        let settings = self.server_config().settings();
        install::subject(self.provider_said(instance)?, settings)
    }

    /// The instances that run the downloaded program of this driver.
    #[must_use]
    pub fn runtime_users(&self, driver: &str) -> Vec<String> {
        let settings = self.server_config().settings();
        install::users(self.providers_said(), settings, driver)
    }

    /// What a page says about installing this provider's program.
    #[must_use]
    pub fn install_part(&self, instance: &str) -> Option<Part> {
        let subject = self.install_subject(instance)?;
        let followed = self.updates.installs.of(instance);
        let state = followed.and_then(|one| one.install.as_ref());
        let shown = install::shown(&subject, state, self.machine_name());
        let read_only = self.updates.session_read() && !self.updates.may_manage();
        let pending = followed.and_then(|one| one.pending);
        let lost = followed.and_then(|one| one.lost.clone());
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let signing_in = self.auth(instance).is_some_and(|auth| {
            matches!(
                auth.phase,
                SignIn::Starting | SignIn::Waiting | SignIn::Verifying
            )
        });
        let off_switch = subject.kind == Kind::Codex && !subject.enabled;
        let why = if !connected {
            Some("Not connected to the server.")
        } else if self.server_updating() {
            Some("Wait for the update of the server.")
        } else if !self.updates.session_read() {
            Some(if self.updates.unread {
                "Could not read what this session may do. Trying again."
            } else {
                "Checking what this session may do…"
            })
        } else if signing_in {
            Some("Wait for the sign-in to finish.")
        } else if off_switch {
            Some("Enable Codex first.")
        } else {
            None
        };
        Some(Part {
            off: pending.is_some() || lost.is_some() || !self.updates.may_manage() || !connected,
            error: followed.and_then(|one| one.error.clone()),
            subject,
            shown,
            read_only,
            pending,
            lost,
            held: signing_in || off_switch || self.server_updating(),
            why,
        })
    }

    /// For a page outside the settings that shows these providers' parts; an empty list when it
    /// closes.
    pub fn watch_installs(&mut self, instances: Vec<String>) {
        self.updates.installs.also = instances;
        self.sync_installs();
    }

    /// Follows the installations that are shown or run.
    pub(crate) fn sync_installs(&mut self) {
        let mut wanted = self.updates.installs.also.clone();
        if self.own_settings_page() == Some(Page::Providers) {
            wanted.extend(self.picked_provider());
        }
        // A configuration that has not come says nothing about what is there.
        if self.server_config().loaded() {
            wanted.retain(|instance| self.install_subject(instance).is_some());
        }
        let ended: Vec<u64> = {
            let state = &mut self.updates.installs;
            if let Some((instance, _)) = &state.removing
                && !wanted.contains(instance)
            {
                state.removing = None;
            }
            let (kept, ended) = std::mem::take(&mut state.followed)
                .into_iter()
                .partition(|one| one.busy() || wanted.contains(&one.instance));
            state.followed = kept;
            let ended: Vec<Followed> = ended;
            ended.into_iter().map(|one| one.number).collect()
        };
        for number in ended {
            self.unfollow(number);
        }
        if !wanted.is_empty() {
            self.need_session();
        }
        for instance in wanted {
            if self.updates.installs.of(&instance).is_none() {
                self.follow_install(instance, None);
            }
        }
    }

    fn follow_install(&mut self, instance: String, state: Option<Install>) {
        let follow = Follow::always(install::SUBSCRIBE, install::payload(&instance));
        let heard = instance.clone();
        let number = self.follow(follow, move |main, news| main.install_news(&heard, news));
        self.updates.installs.followed.push(Followed {
            instance,
            number,
            unheard: state.as_ref().is_some_and(Install::active),
            install: state,
            lost: None,
            pending: None,
            error: None,
        });
    }

    /// The server was paired again: what runs there is followed over the new connection.
    pub(super) fn take_over_installs(&mut self, old: State) {
        for one in old.followed.into_iter().filter(Followed::busy) {
            self.follow_install(one.instance, one.install);
            // Also one that had only been asked for.
            if let Some(last) = self.updates.installs.followed.last_mut() {
                last.unheard = true;
            }
        }
    }

    fn install_news(&mut self, instance: &str, news: News) {
        let Some(one) = self.updates.installs.of_mut(instance) else {
            return;
        };
        match news {
            // What was last heard stands until the new connection says how it is.
            News::Again => {
                one.unheard = one.busy();
                one.lost = None;
            }
            News::Values(states) => {
                if let Some(state) = states.last().and_then(Install::read) {
                    one.install = Some(state);
                    one.unheard = false;
                }
            }
            News::Ended(why) => {
                let why = why.map(|refusal| update::words(&refusal));
                one.lost = Some(why.unwrap_or_else(|| "The setup status ended.".to_owned()));
                one.install = None;
                one.unheard = false;
            }
        }
        // One that nobody looks at is followed only while it runs.
        self.sync_installs();
    }

    /// Asks for the state again after its stream ended.
    pub fn reread_install(&mut self, instance: &str) {
        let followed = &mut self.updates.installs.followed;
        followed.retain(|one| one.instance != instance || one.lost.is_none());
        self.sync_installs();
    }

    /// The press of "Install", "Update" or "Reinstall".
    pub fn start_install(&mut self, instance: &str) {
        let Some(part) = self.install_part(instance) else {
            return;
        };
        if part.off || part.held || part.shown.install.is_none() {
            return;
        }
        let call = Call::change(install::START, install::payload(instance));
        self.ask_install(instance, "Starting installation", call);
    }

    /// The press of "Cancel installation".
    pub fn cancel_install(&mut self, instance: &str) {
        let Some(part) = self.install_part(instance) else {
            return;
        };
        let Some(operation) = part.shown.cancel.filter(|_| !part.off) else {
            return;
        };
        let payload = install::cancel_payload(instance, &operation);
        let call = Call::change(install::CANCEL, payload);
        self.ask_install(instance, "Cancelling installation", call);
    }

    fn can_remove(&self, instance: &str) -> bool {
        { self.install_part(instance) }
            .is_some_and(|part| !part.off && !part.held && part.shown.remove)
    }

    /// The press of "Remove": the question comes first.
    pub fn ask_remove_install(&mut self, instance: &str) {
        if self.can_remove(instance) {
            self.updates.installs.removing = Some((instance.to_owned(), self.updates.now));
        }
    }

    /// The second press of a double press has not read the question.
    pub(crate) fn is_removal_read(&self, now: Millis) -> bool {
        let asked = self.updates.installs.removing.as_ref();
        asked.is_some_and(|(_, asked)| !(0..READING).contains(&(now - asked)))
    }

    pub fn answer_remove_install(&mut self, yes: bool) {
        let Some((instance, _)) = self.updates.installs.removing.clone() else {
            return;
        };
        if yes && !self.is_removal_read(self.updates.now) {
            return;
        }
        self.updates.installs.removing = None;
        if yes && !self.can_remove(&instance) {
            // A question that closes must not look as if it had been done.
            let why = self.install_part(&instance).and_then(|part| part.why);
            let why = why.unwrap_or("It cannot be removed now.");
            if let Some(one) = self.updates.installs.of_mut(&instance) {
                one.error = Some(format!("{why} Nothing was removed."));
            }
        } else if yes {
            let call = Call::change(install::REMOVE, install::payload(&instance));
            self.ask_install(&instance, "Removing runtime", call);
        }
    }

    fn ask_install(&mut self, instance: &str, doing: &'static str, call: Call) {
        let Some(one) = self.updates.installs.of_mut(instance) else {
            return;
        };
        if one.pending.is_some() {
            return;
        }
        one.pending = Some(doing);
        one.error = None;
        let instance = instance.to_owned();
        let starts = call.method == install::START;
        let maybe = if call.method == install::REMOVE {
            "The runtime may have been removed."
        } else {
            "The installation may still be running."
        };
        self.call(call, move |main, answer| {
            if let Some(one) = main.updates.installs.of_mut(&instance) {
                one.pending = None;
                // The stream can still tell of what was before the start: the answer is newer then.
                if starts
                    && let Some(state) = answer.as_ref().ok().and_then(Install::read)
                    && { one.install.as_ref() }
                        .is_none_or(|known| known.operation != state.operation)
                {
                    one.install = Some(state);
                }
                one.error = match answer {
                    Ok(_) => None,
                    Err(refusal) if update::interrupted(&refusal) => None,
                    Err(refusal) if update::timed_out(&refusal) => {
                        Some(format!("The server did not answer. {maybe}"))
                    }
                    Err(refusal) if update::lost(&refusal) => Some(format!(
                        "Connection lost before the server answered. {maybe}"
                    )),
                    Err(refusal) => Some(update::words(&refusal)),
                };
            }
            main.sync_installs();
        });
    }
}
