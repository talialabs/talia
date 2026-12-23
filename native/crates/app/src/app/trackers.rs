//! Settings → Source control: what the server says of its tools, hosts and tracker accounts, the one
//! form that is open, and the question before a token or an account is taken away.
//!
//! A typed token lives in the form's hidden field. It leaves it for the server's call and nowhere
//! else, and goes with the form.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::providers::{self, Reference};
use talia_native_client::trackers::{self, Account, Keyed, Tool};
use talia_native_client::{NOT_REACHED, Refusal};

use super::Main;
use super::notices::Notice;
use super::providers::{SourceAt, SourceDraft};
use super::settings::Page;

const UNREADABLE: &str = "The server's answer could not be read.";

/// The row whose form is open.
#[derive(Clone, PartialEq, Eq)]
pub enum Target {
    /// A host with tokens by host name, by its kind.
    Host(&'static str),
    /// A tracker account, by [`Account::key`].
    Account(String),
    /// A new account of this tracker.
    Add(String),
}

/// What the open question is about to take away.
#[derive(Clone, PartialEq, Eq)]
pub enum Removal {
    Token {
        kind: &'static str,
        host: String,
    },
    Account {
        tracker: String,
        id: Option<String>,
        /// Who the key was when the question was asked; empty for a rejected one.
        who: String,
        workspace: String,
        /// The projects that lose their binding.
        projects: usize,
    },
}

impl Removal {
    #[must_use]
    pub fn of(account: &Account) -> Self {
        Self::Account {
            tracker: account.tracker.clone(),
            id: account.id.clone(),
            who: account.account.clone().unwrap_or_default(),
            workspace: account.workspace.clone().unwrap_or_default(),
            projects: account.projects,
        }
    }

    /// A tracker's account, not a host's token.
    #[must_use]
    pub fn is_account(&self) -> bool {
        matches!(self, Self::Account { .. })
    }

    /// The thing's name in an element's key.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Token { kind, host } => format!("token:{kind}:{host}"),
            Self::Account {
                tracker,
                id,
                who,
                workspace,
                projects,
            } => {
                format!(
                    "account:{tracker}:{}:{who}:{workspace}:{projects}",
                    id.as_deref().unwrap_or_default()
                )
            }
        }
    }
}

pub struct Form {
    /// Tells an answer whether the form it was sent from is still open.
    serial: u64,
    pub of: Target,
    pub host: TextEdit,
    pub token: TextEdit,
    /// The secret provider a host's token can be read from instead.
    pub source: SourceDraft,
    /// What the path's field was last filled from.
    seen: Option<Reference>,
    /// The reference that was committed here and is not saved, with the host it was for.
    pub picked: Option<(String, Option<Reference>)>,
    /// What a tracker needs beside its key, in its order.
    pub fields: Vec<(String, TextEdit)>,
    pub saving: bool,
    pub problem: Option<String>,
}

fn hidden() -> TextEdit {
    TextEdit::new("").secure()
}

#[derive(Default)]
pub struct State {
    /// The page is on screen.
    shown: bool,
    tools: Option<Vec<Tool>>,
    tools_problem: Option<String>,
    scanning: bool,
    accounts: Option<Vec<Account>>,
    accounts_problem: Option<String>,
    form: Option<Form>,
    serial: u64,
    asked: Option<Removal>,
    /// The newest scan and read; an older answer that comes later is left alone.
    scan: u64,
    read: u64,
    /// The changes that are not answered, by their number and what they are about.
    sending: Vec<(u64, String)>,
    /// A change was answered and the list from after it is not in: what is shown may be old.
    stale: bool,
}

impl Main {
    /// The settings were opened, changed their page or were closed.
    pub(super) fn sync_trackers(&mut self) {
        let shown = self.settings_page() == Some(Page::SourceControl);
        if shown == self.trackers.shown {
            return;
        }
        self.trackers.shown = shown;
        // What was typed or asked goes with the page.
        self.trackers.form = None;
        self.trackers.asked = None;
        if shown {
            self.scan_tools();
            self.read_accounts();
        }
    }

    pub fn scan_tools(&mut self) {
        if !self.trackers.scanning {
            self.scan_anew();
        }
    }

    /// Scans also while a scan is on its way, which may have looked before a change.
    fn scan_anew(&mut self) {
        self.trackers.scan += 1;
        let number = self.trackers.scan;
        self.trackers.scanning = true;
        self.trackers.tools_problem = None;
        self.call(trackers::discover(), move |main, answer| {
            if main.trackers.scan != number {
                return;
            }
            main.trackers.scanning = false;
            match answer.map(|found| trackers::tools(&found)) {
                Ok(Some(tools)) => main.trackers.tools = Some(tools),
                Ok(None) => main.trackers.tools_problem = Some(UNREADABLE.to_owned()),
                Err(refusal) => main.trackers.tools_problem = Some(trackers::why(&refusal, "")),
            }
        });
    }

    pub fn read_accounts(&mut self) {
        self.trackers.read += 1;
        let number = self.trackers.read;
        self.trackers.accounts_problem = None;
        self.call(trackers::list(), move |main, answer| {
            if main.trackers.read != number {
                return;
            }
            match answer.map(|found| trackers::accounts(&found)) {
                Ok(Some(accounts)) => {
                    main.trackers.accounts = Some(accounts);
                    main.trackers.stale = false;
                    main.sync_forget();
                }
                Ok(None) => main.trackers.accounts_problem = Some(UNREADABLE.to_owned()),
                Err(refusal) => main.trackers.accounts_problem = Some(trackers::why(&refusal, "")),
            }
        });
    }

    #[must_use]
    pub fn tools(&self) -> Option<&[Tool]> {
        self.trackers.tools.as_deref()
    }

    #[must_use]
    pub fn tools_problem(&self) -> Option<&str> {
        self.trackers.tools_problem.as_deref()
    }

    #[must_use]
    pub fn scanning_tools(&self) -> bool {
        self.trackers.scanning
    }

    #[must_use]
    pub fn tracker_accounts(&self) -> Option<&[Account]> {
        self.trackers.accounts.as_deref()
    }

    #[must_use]
    pub fn accounts_problem(&self) -> Option<&str> {
        self.trackers.accounts_problem.as_deref()
    }

    #[must_use]
    pub fn tracker_form(&self) -> Option<&Form> {
        self.trackers.form.as_ref()
    }

    /// The form's field: the token, the host, or one of the tracker's own by its place.
    pub fn tracker_token_mut(&mut self) -> Option<&mut TextEdit> {
        self.trackers.form.as_mut().map(|form| &mut form.token)
    }

    /// The path of the secret provider, in the host's form.
    pub fn tracker_path_mut(&mut self) -> Option<&mut TextEdit> {
        let form = self.trackers.form.as_mut()?;
        Some(&mut form.source.reference)
    }

    pub fn tracker_host_mut(&mut self) -> Option<&mut TextEdit> {
        self.trackers.form.as_mut().map(|form| &mut form.host)
    }

    pub fn tracker_field_mut(&mut self, index: usize) -> Option<&mut TextEdit> {
        let form = self.trackers.form.as_mut()?;
        form.fields.get_mut(index).map(|(_, edit)| edit)
    }

    /// Opens the form of `target`, or closes it when it is the open one.
    pub fn toggle_tracker_form(&mut self, target: Target) {
        if self
            .trackers
            .form
            .as_ref()
            .is_some_and(|form| form.of == target)
        {
            self.trackers.form = None;
            return;
        }
        let account = |key: &str| {
            self.tracker_accounts()
                .and_then(|all| all.iter().find(|one| one.key() == key))
        };
        let (host, fields) = match &target {
            Target::Host(kind) => {
                let host = trackers::keyed(kind).map_or("", |one| one.public_host);
                (host, Vec::new())
            }
            Target::Account(key) => {
                let fields = account(key).map(|account| {
                    let saved = |key: &str| {
                        let found = account.values.iter().find(|(name, _)| name == key);
                        found.map_or("", |(_, value)| value.as_str())
                    };
                    let fields = account.fields.iter();
                    fields
                        .map(|field| (field.key.clone(), TextEdit::new(saved(&field.key))))
                        .collect()
                });
                ("", fields.unwrap_or_default())
            }
            Target::Add(tracker) => {
                let fields = account(&format!("{tracker}:")).map(|account| {
                    let fields = account.fields.iter();
                    fields
                        .map(|field| (field.key.clone(), TextEdit::new("")))
                        .collect()
                });
                ("", fields.unwrap_or_default())
            }
        };
        self.trackers.serial += 1;
        self.trackers.form = Some(Form {
            serial: self.trackers.serial,
            host: TextEdit::new(host),
            of: target,
            token: hidden(),
            source: SourceDraft::new(None),
            seen: None,
            picked: None,
            fields,
            saving: false,
            problem: None,
        });
        self.reseed_forge_source();
    }

    /// The reference the token form stands for: the one committed there, else the host's own.
    #[must_use]
    pub fn forge_reference(&self) -> Option<Reference> {
        let form = self.trackers.form.as_ref()?;
        let Target::Host(kind) = &form.of else {
            return None;
        };
        let host = trackers::host_name(&form.host.text);
        match &form.picked {
            Some((of, from)) if *of == host => from.clone(),
            _ => trackers::saved_reference(&self.server_config().value()["settings"], kind, &host),
        }
    }

    /// Follows a change of the host or of the saved tokens.
    pub(super) fn reseed_forge_source(&mut self) {
        let now = self.forge_reference();
        if let Some(form) = &mut self.trackers.form {
            form.source.reseed(form.seen.as_ref(), now.as_ref());
            form.seen = now;
        }
    }

    /// The host was typed in: the path beside it is the new host's.
    pub fn tracker_host_typed(&mut self) {
        let shown = self.trackers.form.as_mut();
        if let Some(form) = shown {
            // What was picked or typed for another host does not move to this one.
            form.source = SourceDraft::new(None);
            form.picked = None;
            form.seen = None;
        }
        self.reseed_forge_source();
    }

    pub(super) fn forge_source(&mut self) -> Option<(&mut SourceDraft, Option<Reference>)> {
        let committed = self.forge_reference();
        let form = self.trackers.form.as_mut()?;
        Some((&mut form.source, committed))
    }

    pub(super) fn set_forge_source(&mut self, from: Option<Reference>) {
        if let Some(form) = &mut self.trackers.form {
            form.picked = Some((trackers::host_name(&form.host.text), from));
        }
    }

    /// Whether there is a token to save: one that was typed, or a path that reads.
    #[must_use]
    pub fn has_token_to_save(&self) -> bool {
        let Some(form) = &self.trackers.form else {
            return false;
        };
        let committed = self.forge_reference();
        let Some(provider) = form.source.provider(committed.as_ref()) else {
            return !form.token.text.trim().is_empty();
        };
        let sources = providers::sources(self.server_config().value());
        let known = sources.iter().any(|one| one.id == provider);
        providers::parse(known, provider, &form.source.reference.text).is_some()
    }

    /// Sends the typed token; the field is empty from here on.
    pub fn save_token(&mut self) {
        // Return under an open question is not an answer to it, nor a save.
        let account = self
            .trackers
            .form
            .as_ref()
            .is_some_and(|form| !matches!(form.of, Target::Host(_)));
        if self.forget_asked().is_some() || self.locked(account).is_some() {
            return;
        }
        let adds = self.adds_accounts();
        // A path that is still being typed is taken as it stands.
        self.commit_reference(SourceAt::Forge);
        let committed = self.forge_reference();
        let Some(form) = &mut self.trackers.form else {
            return;
        };
        // A provider that is picked holds the save until its path reads.
        let referenced = form.source.provider(committed.as_ref()).is_some();
        if referenced && (form.source.picked.is_some() || form.source.invalid) {
            return;
        }
        let from = committed.filter(|_| referenced);
        let token = form.token.text.trim().to_owned();
        if form.saving || (token.is_empty() && from.is_none()) {
            return;
        }
        let serial = form.serial;
        let (call, name) = match &form.of {
            Target::Host(kind) => {
                let host = trackers::host_name(&form.host.text);
                let Some(keyed) = trackers::keyed(kind) else {
                    return;
                };
                if host.is_empty() {
                    form.problem = Some("Enter the host first.".to_owned());
                    return;
                }
                let call = match &from {
                    Some(from) => trackers::set_token_reference(kind, &host, from),
                    None => trackers::set_token(kind, &host, &token),
                };
                (call, keyed.label.to_owned())
            }
            Target::Account(key) | Target::Add(key) => {
                let add = matches!(form.of, Target::Add(_));
                // An older server would take it for the first account's new key.
                if add && !adds {
                    return;
                }
                let key = if add { format!("{key}:") } else { key.clone() };
                let all = self.trackers.accounts.as_deref().unwrap_or_default();
                let Some(account) = all.iter().find(|one| one.key() == key) else {
                    return;
                };
                let empty = form
                    .fields
                    .iter()
                    .position(|(_, e)| e.text.trim().is_empty());
                if let Some(field) = empty.and_then(|at| account.fields.get(at)) {
                    let label = field.label.to_lowercase();
                    form.problem = Some(format!("Enter the {label} first."));
                    return;
                }
                let fields: Vec<(String, String)> = form
                    .fields
                    .iter()
                    .map(|(key, edit)| (key.clone(), edit.text.clone()))
                    .collect();
                let id = if add { None } else { account.id.as_deref() };
                let call = trackers::connect(&account.tracker, id, add, &token, &fields);
                (call, account.name.clone())
            }
        };
        form.token = hidden();
        form.saving = true;
        form.problem = None;
        let number = self.begin_change(&name);
        self.call(call, move |main, answer| {
            main.token_saved(number, serial, &name, &token, answer);
        });
    }

    fn begin_change(&mut self, name: &str) -> u64 {
        self.trackers.serial += 1;
        let number = self.trackers.serial;
        self.trackers.sending.push((number, name.to_owned()));
        number
    }

    fn token_saved(
        &mut self,
        number: u64,
        serial: u64,
        name: &str,
        token: &str,
        answer: Result<Value, Refusal>,
    ) {
        self.trackers.sending.retain(|one| one.0 != number);
        let never_sent = answer.as_ref().is_err_and(Refusal::never_sent);
        let failed = answer.err().map(|refusal| {
            if lost(&refusal) {
                "No answer from the server: the token may have been saved.".to_owned()
            } else {
                trackers::why(&refusal, token)
            }
        });
        let open = self
            .trackers
            .form
            .as_mut()
            .filter(|one| one.serial == serial);
        match (open, &failed) {
            (Some(form), _) => {
                form.saving = false;
                form.problem.clone_from(&failed);
                if failed.is_none() && matches!(form.of, Target::Add(_)) {
                    self.trackers.form = None;
                } else if failed.is_none() {
                    // The settings say from here on what the host has.
                    form.picked = None;
                    self.reseed_forge_source();
                }
            }
            (None, Some(why)) => {
                self.notify(Notice::error(format!("{name}: {why}")));
            }
            (None, None) => {}
        }
        // Whatever it said, what the server has now is looked up.
        if !never_sent {
            self.after_a_change();
        }
    }

    fn after_a_change(&mut self) {
        self.trackers.stale = true;
        // What was asked for before this answer no longer counts.
        self.trackers.read += 1;
        self.trackers.scan += 1;
        self.trackers.scanning = false;
        if self.trackers.shown {
            self.scan_anew();
            self.read_accounts();
        }
    }

    /// The connection is back: what the page shows is asked for again.
    pub(super) fn trackers_reconnected(&mut self) {
        if self.trackers.shown {
            self.scan_anew();
            self.read_accounts();
        }
    }

    /// Why nothing of this kind is saved or removed now, in the words said beside the buttons. A
    /// tracker account also waits for the list from after a change: its row could be another key's
    /// by then. A host's token is named by its host, so it waits only for what is not answered.
    #[must_use]
    pub fn locked(&self, account: bool) -> Option<&'static str> {
        if !self.trackers.sending.is_empty() {
            Some("Waiting for the server to answer the last change.")
        } else if !account || !self.trackers.stale {
            None
        } else if self.trackers.accounts_problem.is_some() {
            Some("Accounts stay locked until their list can be read.")
        } else {
            Some("Reading the accounts again…")
        }
    }

    /// Whether the server can keep more than one account of a tracker.
    #[must_use]
    pub fn adds_accounts(&self) -> bool {
        self.server_config().value()["environment"]["capabilities"]["issueTrackerAccounts"] == true
    }

    /// Puts a question away for good once what it names is gone.
    pub(super) fn sync_forget(&mut self) {
        if self.forget_asked().is_none() {
            self.trackers.asked = None;
        }
    }

    /// The screen is put aside: a typed token and an open question do not wait in it.
    pub(super) fn drop_tracker_form(&mut self) {
        self.trackers.form = None;
        self.trackers.asked = None;
    }

    /// The connection of `old` was replaced: what it had sent is not answered here any more.
    pub(super) fn trackers_taken_over(&mut self, old: &State) {
        for (_, name) in &old.sending {
            let words = "the connection was replaced before the answer. The change may have been \
                         made.";
            self.notify(Notice::error(format!("{name}: {words}")));
        }
    }

    fn still_there(&self, asked: &Removal) -> bool {
        match asked {
            Removal::Token { kind, host } => {
                let settings = self.server_config().settings();
                trackers::saved_hosts(settings, kind).contains(host)
            }
            Removal::Account { .. } => self
                .tracker_accounts()
                .unwrap_or_default()
                .iter()
                .any(|one| one.connected && Removal::of(one) == *asked),
        }
    }

    pub fn ask_forget(&mut self, removal: Removal) {
        if self.locked(removal.is_account()).is_some() {
            return;
        }
        self.trackers.asked = Some(removal);
    }

    /// The open question, while what it names is still there.
    #[must_use]
    pub fn forget_asked(&self) -> Option<&Removal> {
        let asked = self.trackers.asked.as_ref();
        asked.filter(|asked| self.still_there(asked))
    }

    pub fn dismiss_forget(&mut self) {
        self.trackers.asked = None;
    }

    /// Answers the question about `about`; a press meant for another question does nothing.
    pub fn answer_forget(&mut self, about: &Removal, yes: bool) {
        if self.trackers.asked.as_ref() != Some(about)
            || (yes && self.locked(about.is_account()).is_some())
        {
            return;
        }
        self.trackers.asked = None;
        if !yes || !self.still_there(about) {
            return;
        }
        let name = self.name_of(about);
        let call = match about {
            Removal::Token { kind, host } => trackers::set_token(kind, host, ""),
            Removal::Account { tracker, id, .. } => trackers::disconnect(tracker, id.as_deref()),
        };
        let number = self.begin_change(&name);
        self.call(call, move |main, answer| {
            main.trackers.sending.retain(|one| one.0 != number);
            let Err(refusal) = answer else {
                return main.after_a_change();
            };
            if !refusal.never_sent() {
                main.after_a_change();
            }
            let words = if lost(&refusal) {
                format!("No answer from the server: {name} may have been removed.")
            } else {
                format!("Could not remove {name}: {}", trackers::why(&refusal, ""))
            };
            main.notify(Notice::error(words));
        });
    }

    /// What a removal takes away, in words that tell it from every other.
    #[must_use]
    pub fn name_of(&self, removal: &Removal) -> String {
        match removal {
            Removal::Token { kind, host } => {
                let label = trackers::keyed(kind).map_or(*kind, |one| one.label);
                format!("the {label} token for {host}")
            }
            Removal::Account {
                tracker,
                id,
                who,
                workspace,
                ..
            } => {
                let all = self.tracker_accounts().unwrap_or_default();
                let of: Vec<&Account> = all.iter().filter(|one| &one.tracker == tracker).collect();
                let name = of.first().map_or(tracker.as_str(), |one| one.name.as_str());
                let alike = of.iter().filter(|one| {
                    one.account.as_deref().unwrap_or_default() == who
                        && one.workspace.as_deref().unwrap_or_default() == workspace
                });
                // Two that read the same are told apart by their place among the tracker's rows.
                let place = of.iter().position(|one| &one.id == id);
                let name = match place {
                    Some(at) if alike.count() > 1 => format!("{} {name}", ordinal(at + 1)),
                    _ => name.to_owned(),
                };
                let mut words = if who.is_empty() {
                    format!("the {name} account with the rejected key")
                } else {
                    format!("the {name} account {who}")
                };
                if !workspace.is_empty() {
                    words = format!("{words} ({workspace})");
                }
                words
            }
        }
    }

    /// Whether the server has said its settings, and so which tokens it keeps.
    #[must_use]
    pub fn knows_tokens(&self) -> bool {
        !self.server_config().settings().is_null()
    }

    /// The hosts of this kind with a saved token.
    #[must_use]
    pub fn saved_hosts(&self, keyed: &Keyed) -> Vec<String> {
        trackers::saved_hosts(self.server_config().settings(), keyed.kind)
    }
}

fn ordinal(number: usize) -> String {
    let words = ["first", "second", "third", "fourth", "fifth"];
    if let Some(word) = number.checked_sub(1).and_then(|at| words.get(at)) {
        return (*word).to_owned();
    }
    let end = match (number % 10, number % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{number}{end}")
}

/// The call went out and was not answered: it may have been done.
fn lost(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && !refusal.never_sent()
}
