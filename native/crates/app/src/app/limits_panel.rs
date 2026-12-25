//! `/usage-limits`: the limits of the thread's provider, over the message field (the web app's
//! `useUsageLimitsPanel.ts`), and the pop-up with the same under the share of the low-usage notice.

use std::collections::{HashMap, HashSet};

use talia_native_client::limits;
use talia_native_client::time::Millis;
use talia_native_client::usage::pools::panel::{self, Report};

use super::Main;
use super::notices::Notice;

#[derive(Debug)]
struct Open {
    /// What the limits were opened for: they go when the thread goes on.
    key: String,
    /// The accounts whose address is shown.
    revealed: HashSet<String>,
}

#[derive(Debug, Default)]
pub struct State {
    /// By thread.
    open: HashMap<String, Open>,
    /// The thread whose notice has its pop-up open, and the accounts shown in it.
    low: Option<(String, HashSet<String>)>,
}

/// Where the accounts are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Panel,
    PopUp,
}

impl Main {
    /// The instance whose limits count for the open thread, and the model it runs. What is chosen
    /// for the next message counts once the thread can go on with it; else the message is what
    /// hands the thread over (`resolveComposerProviderSelection`).
    #[must_use]
    pub fn usage_account(&self) -> Option<(String, Option<String>)> {
        let row = self.thread_row()?;
        let chosen = self.selection_of(row);
        let started = self.new_draft().is_none()
            && (row.run.requested.is_some()
                || self.thread().is_some_and(|thread| !thread.items.is_empty()));
        let own = if row.provider.is_empty() {
            &row.selection.instance_id
        } else {
            &row.provider
        };
        let config = self.server_config().value();
        if !started || limits::goes_on_with(config, own, &chosen.instance_id) {
            let chosen = chosen.into_owned();
            return Some((chosen.instance_id, Some(chosen.model)));
        }
        let model = (row.selection.instance_id == *own).then(|| row.selection.model.clone());
        Some((own.clone(), model))
    }

    /// What is known of the limits that count for the open thread: of the accounts that its model
    /// may use up, or, in the notice's pop-up, of all.
    #[must_use]
    pub fn limits_report(&self, place: Place, now: Millis) -> Option<Report> {
        let config = self.server_config();
        let (instance, model) = self.usage_account().filter(|_| config.loaded())?;
        let model = model.filter(|_| place == Place::Panel);
        panel::read(config.value(), &instance, model.as_deref(), now)
    }

    /// Whether there is anything to show of them.
    #[must_use]
    pub fn limits_known(&self) -> bool {
        let Some((instance, _)) = self.usage_account() else {
            return false;
        };
        let driver = (self.catalog().provider(&instance)).map(|one| one.driver.as_str());
        driver.is_some_and(|driver| panel::offered(self.server_config().value(), driver))
    }

    /// Whether `/usage-limits` is the app's here. With anything beside the words it is a message.
    pub(super) fn limits_offered(&self) -> bool {
        let Some(thread) = self.thread_id() else {
            return false;
        };
        self.limits_known()
            && self.editing_queued().is_none()
            && self.pictures().is_empty()
            && self.files().is_empty()
            && !self.is_awaited(thread)
            && self.message_context(thread, &self.draft_words()).is_none()
    }

    /// The message field is sent with `/usage-limits` as its whole message. True when nothing else
    /// is to be done with it.
    pub(super) fn limits_command(&mut self) -> bool {
        if !panel::is_command(&self.draft_words()) || !self.limits_offered() {
            return false;
        }
        if self.open_limits_panel() {
            self.draft.replace_text("");
        }
        true
    }

    /// The thread, its account, its newest run and what it waits for an answer to.
    fn limits_key(&self) -> Option<String> {
        let row = self.thread_row()?;
        let (instance, _) = self.usage_account()?;
        let asked = (self.approvals().next().map(|one| one.request.as_str()))
            .or_else(|| self.question().map(|one| one.request.as_str()));
        Some(format!(
            "{}\0{instance}\0{:?}\0{}",
            row.id,
            row.run.requested,
            asked.unwrap_or_default()
        ))
    }

    /// Shows the limits over the message field. False where nothing is known of them, which a
    /// notice says.
    pub fn open_limits_panel(&mut self) -> bool {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        // The time only counts down in it.
        let key = { self.limits_report(Place::Panel, 0).and(self.limits_key()) };
        let Some(key) = key else {
            self.limits_panel.open.remove(&thread);
            self.notify(Notice::info(
                "Usage limits are unavailable for this provider",
            ));
            return false;
        };
        let revealed = HashSet::new();
        self.limits_panel
            .open
            .insert(thread, Open { key, revealed });
        true
    }

    /// The open limits of the thread, while they are of what they were opened for.
    #[must_use]
    pub fn limits_panel(&self, now: Millis) -> Option<Report> {
        let open = self.limits_panel.open.get(self.thread_id()?)?;
        (self.limits_key()? == open.key)
            .then(|| self.limits_report(Place::Panel, now))
            .flatten()
    }

    pub fn close_limits_panel(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.drop_limits_panel(&thread);
        }
    }

    /// Something was sent into the thread, which spends its limits.
    pub(super) fn drop_limits_panel(&mut self, thread: &str) {
        self.limits_panel.open.remove(thread);
    }

    /// The low-usage notice's pop-up is open.
    #[must_use]
    pub fn low_open(&self) -> bool {
        let of = self.limits_panel.low.as_ref().map(|(of, _)| of.as_str());
        of.is_some() && of == self.thread_id()
    }

    pub fn toggle_low(&mut self) {
        let open = self.low_open();
        let thread = self.thread_id().filter(|_| !open);
        self.limits_panel.low = thread.map(|thread| (thread.to_owned(), HashSet::new()));
    }

    pub fn close_low(&mut self) {
        self.limits_panel.low = None;
    }

    #[must_use]
    pub fn limits_address_shown(&self, place: Place, account: &str) -> bool {
        let Some(thread) = self.thread_id() else {
            return false;
        };
        let shown = match place {
            Place::Panel => { self.limits_panel.open.get(thread) }.map(|open| &open.revealed),
            Place::PopUp => { self.limits_panel.low.as_ref() }.map(|(_, revealed)| revealed),
        };
        shown.is_some_and(|shown| shown.contains(account))
    }

    pub fn toggle_limits_address(&mut self, place: Place, account: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let shown = match place {
            Place::Panel => {
                { self.limits_panel.open.get_mut(&thread) }.map(|open| &mut open.revealed)
            }
            Place::PopUp => { self.limits_panel.low.as_mut() }.map(|(_, revealed)| revealed),
        };
        if let Some(shown) = shown
            && !shown.remove(account)
        {
            shown.insert(account.to_owned());
        }
    }

    /// Forgets what is open of a thread that is no longer shown or has gone on. While its account
    /// is not known, as in a reconnection, it stays.
    pub(super) fn settle_limits(&mut self, now: Millis) {
        if self.limits_panel.open.is_empty() && self.limits_panel.low.is_none() {
            return;
        }
        let shown = self.of_panes(|main| {
            let thread = main.thread_id()?.to_owned();
            Some((thread, main.limits_key(), main.low_limit(now).is_some()))
        });
        let shown: Vec<_> = shown.into_iter().flatten().collect();
        let find = |thread: &str| shown.iter().find(|(one, ..)| one == thread);
        self.limits_panel.open.retain(|thread, open| {
            find(thread).is_some_and(|(_, key, _)| key.as_ref().is_none_or(|key| *key == open.key))
        });
        let low = self.limits_panel.low.as_ref();
        if low.is_some_and(|(thread, _)| !find(thread).is_some_and(|(.., low)| *low)) {
            self.limits_panel.low = None;
        }
    }
}
