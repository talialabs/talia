//! `/usage-limits`: the limits of the thread's provider, over the message field (the web app's
//! `useUsageLimitsPanel.ts`).

use std::collections::{HashMap, HashSet};

use talia_native_client::limits;
use talia_native_client::spread;
use talia_native_client::time::Millis;
use talia_native_client::usage::pools::panel::{self, Report};

use super::Main;
use super::notices::Notice;
use super::pill_notices::Over;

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
        // One that cannot be used any more limits nothing.
        let gone = !spread::offers(config, &row.project_id, own);
        if !started || gone || limits::goes_on_with(config, own, &chosen.instance_id) {
            let chosen = chosen.into_owned();
            return Some((chosen.instance_id, Some(chosen.model)));
        }
        let model = (row.selection.instance_id == *own).then(|| row.selection.model.clone());
        Some((own.clone(), model))
    }

    /// What is known of the limits that count for the open thread: of the accounts that its model
    /// may use up.
    #[must_use]
    pub fn limits_report(&self, now: Millis) -> Option<Report> {
        let config = self.server_config();
        let (instance, model) = self.usage_account().filter(|_| config.loaded())?;
        panel::read(
            config.value(),
            &instance,
            model.as_deref(),
            now,
            self.limits_checks(false),
        )
    }

    /// Whether there is anything to show of them.
    #[must_use]
    pub fn limits_known(&self) -> bool {
        let Some((instance, _)) = self.usage_account() else {
            return false;
        };
        panel::offered_to(self.server_config().value(), &instance)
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
        let key = self.limits_report(0).and(self.limits_key());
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
        self.unfold_notice(Over::Accounts);
        true
    }

    /// The open limits of the thread, while they are of what they were opened for.
    #[must_use]
    pub fn limits_panel(&self, now: Millis) -> Option<Report> {
        let open = self.limits_panel.open.get(self.thread_id()?)?;
        (self.limits_key()? == open.key)
            .then(|| self.limits_report(now))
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

    #[must_use]
    pub fn limits_address_shown(&self, account: &str) -> bool {
        let open = { self.thread_id() }.and_then(|thread| self.limits_panel.open.get(thread));
        open.is_some_and(|open| open.revealed.contains(account))
    }

    pub fn toggle_limits_address(&mut self, account: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if let Some(open) = self.limits_panel.open.get_mut(&thread)
            && !open.revealed.remove(account)
        {
            open.revealed.insert(account.to_owned());
        }
    }

    /// Forgets what is open of a thread that is no longer shown or has gone on. While its account
    /// is not known, as in a reconnection, it stays.
    pub(super) fn settle_limits(&mut self) {
        if self.limits_panel.open.is_empty() {
            return;
        }
        let shown = self.of_panes(|main| Some((main.thread_id()?.to_owned(), main.limits_key())));
        let shown: Vec<_> = shown.into_iter().flatten().collect();
        self.limits_panel.open.retain(|thread, open| {
            let key = { shown.iter() }.find(|(one, _)| one == thread);
            key.is_some_and(|(_, key)| key.as_ref().is_none_or(|key| *key == open.key))
        });
    }
}
