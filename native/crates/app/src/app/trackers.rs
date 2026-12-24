//! Settings → Source control: what the server says of its tools, hosts and tracker accounts, the one
//! form that is open, and the question before a token or an account is taken away.
//!
//! A typed token lives in the form's hidden field. It leaves it for the server's call and nowhere
//! else, and goes with the form.

use std::collections::BTreeSet;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::providers::{self, Reference};
use talia_native_client::starts::projects;
use talia_native_client::trackers::{self, Account, Fielded, Keyed, Slot, Tool};
use talia_native_client::{NOT_REACHED, Refusal, usage};

use super::Main;
use super::notices::Notice;
use super::providers::{SourceAt, SourceDraft};
use super::settings::Page;

pub mod app_sign_in;
pub mod project_account;
mod rules;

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
    /// All that is saved of a host with fields.
    Fields {
        kind: &'static str,
        keys: Vec<&'static str>,
        /// What of it is no secret, to name it by.
        plain: String,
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
            Self::Fields { kind, keys, plain } => {
                format!("fields:{kind}:{}:{plain}", keys.join("+"))
            }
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
    /// The host the token was typed for: another one starts with an empty field.
    host_of: String,
    pub token: TextEdit,
    /// The secret provider a host's token can be read from instead.
    pub source: SourceDraft,
    /// What the path's field was last filled from.
    seen: Option<Reference>,
    /// The reference that was committed here and is not saved, with the host it was for.
    pub picked: Option<(String, Option<Reference>)>,
    /// What a tracker needs beside its key, in its order.
    pub fields: Vec<(String, TextEdit)>,
    /// What each field held when it was last filled: a field that reads otherwise was edited.
    opened: Vec<String>,
    pub saving: bool,
    pub problem: Option<String>,
}

fn hidden() -> TextEdit {
    TextEdit::new("").secure()
}

impl Form {
    /// Something was typed here and is not saved.
    fn written(&self) -> bool {
        let fields = self.fields.iter().zip(&self.opened);
        let mut fields = fields.map(|((_, edit), opened)| edit.text != *opened);
        !self.token.text.is_empty() || fields.any(|edited| edited)
    }

    /// The server took these: they leave their fields. What it refused, or did not answer,
    /// stays for another press.
    fn taken(&mut self, secrets: &[String]) {
        let sent = |edit: &TextEdit| secrets.iter().any(|one| one == edit.text.trim());
        if sent(&self.token) {
            self.token = hidden();
        }
        let Target::Host(kind) = &self.of else {
            return;
        };
        let slots = trackers::fielded(kind).map_or(&[][..], |one| one.slots);
        for (slot, (_, edit)) in slots.iter().zip(&mut self.fields) {
            if slot.secret && sent(edit) {
                *edit = hidden();
            }
        }
    }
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
    /// The forms of the rows that are not the open one. Each row keeps what was typed into its
    /// own, as the web app's rows do; all of it goes with the page.
    kept: Vec<Form>,
    serial: u64,
    asked: Option<Removal>,
    /// The newest scan and read; an older answer that comes later is left alone.
    scan: u64,
    read: u64,
    /// The hosts whose switch was pressed and not answered yet.
    offering: Vec<(String, String)>,
    /// Whether this session may write settings; `None` until the server has said.
    may_write: Option<bool>,
    checking: bool,
    /// The changes that are not answered, by their number and what they are about.
    sending: Vec<(u64, String)>,
    /// A change was answered and the list from after it is not in: what is shown may be old.
    stale: bool,
    /// The list of the account rules or of a project's scopes that is open.
    chooser: Option<String>,
    /// Which hidden logins were asked for; forgotten with the page.
    revealed: BTreeSet<String>,
    /// The settings may miss a change: the account rules wait for them.
    unread: bool,
    /// The last asking for them was refused.
    unreadable: bool,
    /// The newest asking for them.
    reading: u64,
    /// The GitHub App's sign-in card.
    sign_in: app_sign_in::State,
    /// The login row of the project whose page is open.
    project: project_account::State,
}

impl Main {
    /// The settings were opened, changed their page or were closed.
    pub(super) fn sync_trackers(&mut self) {
        let shown = self.own_settings_page() == Some(Page::SourceControl);
        if shown == self.trackers.shown {
            return;
        }
        self.trackers.shown = shown;
        // What was typed or asked goes with the page.
        self.trackers.chooser = None;
        self.trackers.revealed.clear();
        self.trackers.form = None;
        self.trackers.kept.clear();
        self.trackers.asked = None;
        self.trackers.may_write = None;
        self.trackers.checking = false;
        self.trackers.sign_in.leave();
        if shown {
            self.check_may_write_trackers();
            self.scan_tools();
            self.read_accounts();
            if self.trackers.unread {
                self.read_settings_again();
            }
        }
    }

    /// Whether the logins hidden behind `what` are shown.
    #[must_use]
    pub fn login_shown(&self, what: &str) -> bool {
        self.trackers.revealed.contains(what)
    }

    pub fn toggle_login(&mut self, what: &str) {
        if !self.trackers.revealed.remove(what) {
            self.trackers.revealed.insert(what.to_owned());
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

    /// A row that is not open holds something that was typed.
    #[must_use]
    pub fn has_tracker_drafts(&self) -> bool {
        self.trackers.kept.iter().any(Form::written)
    }

    /// Opens the form of `target`, or closes it when it is the open one. A row finds its form as
    /// it left it when another was opened. Closing that of a new account is its Cancel, which drops
    /// it, and a host's row forgets what was typed when it is closed, as the web app's does.
    pub fn toggle_tracker_form(&mut self, target: Target) {
        self.trackers.chooser = None;
        if let Some(shown) = self.trackers.form.take() {
            let same = shown.of == target;
            if !(same && matches!(target, Target::Add(_) | Target::Host(_))) {
                self.trackers.kept.push(shown);
            }
            if same {
                return;
            }
        }
        let kept = self.trackers.kept.iter().position(|one| one.of == target);
        if let Some(at) = kept {
            self.trackers.form = Some(self.trackers.kept.remove(at));
            // The settings may have changed meanwhile.
            self.trackers_follow_settings();
            self.reseed_forge_source();
            return;
        }
        let account = |key: &str| {
            self.tracker_accounts()
                .and_then(|all| all.iter().find(|one| one.key() == key))
        };
        let (host, fields): (_, Vec<(String, TextEdit)>) = match &target {
            Target::Host(kind) => {
                let host = trackers::keyed(kind).map_or("", |one| one.public_host);
                let fields = trackers::fielded(kind).map(|one| {
                    let slots = one.slots.iter();
                    slots
                        .map(|slot| (slot.key.to_owned(), self.fresh(one.kind, slot)))
                        .collect()
                });
                (host, fields.unwrap_or_default())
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
        let opened = fields.iter().map(|(_, edit)| edit.text.clone()).collect();
        self.trackers.serial += 1;
        self.trackers.form = Some(Form {
            serial: self.trackers.serial,
            host: TextEdit::new(host),
            host_of: trackers::host_name(host),
            of: target,
            token: hidden(),
            source: SourceDraft::new(None),
            seen: None,
            picked: None,
            fields,
            opened,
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
            // A token is not saved for a host it was not typed for.
            let host = trackers::host_name(&form.host.text);
            if host != form.host_of {
                form.host_of = host;
                form.token = hidden();
            }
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

    /// Sends the typed token; it stays in its field until the server has taken it.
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
        if self.form_managed().is_some() {
            return;
        }
        let adds = self.adds_accounts();
        let typed = self.fields_to_send();
        let known = self.knows_tokens();
        let Some(form) = &self.trackers.form else {
            return;
        };
        if form.saving {
            return;
        }
        if let Target::Host(kind) = &form.of
            && let Some(one) = trackers::fielded(kind)
        {
            if typed.is_empty() || !known {
                return;
            }
            self.send_fields(one, &typed);
            return;
        }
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
        if token.is_empty() && from.is_none() {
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
        form.saving = true;
        form.problem = None;
        let number = self.begin_change(&name);
        self.call(call, move |main, answer| {
            main.token_saved(number, serial, &name, &[token], answer);
        });
    }

    /// A field of a new form: what is no secret starts with what is saved.
    fn fresh(&self, kind: &str, slot: &Slot) -> TextEdit {
        if slot.secret {
            return hidden();
        }
        let settings = self.server_config().settings();
        TextEdit::new(trackers::saved_field(settings, kind, slot.key).unwrap_or_default())
    }

    /// Whether Save of a host's fields has anything to send. Copies nothing of them.
    #[must_use]
    pub fn has_fields_to_send(&self) -> bool {
        self.edited_fields().next().is_some()
    }

    /// Each typed secret, and each other field that was edited since it was filled.
    fn edited_fields(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let form = self.trackers.form.as_ref();
        let host = form.and_then(|form| match &form.of {
            Target::Host(kind) => Some((trackers::fielded(kind)?, form)),
            _ => None,
        });
        host.into_iter().flat_map(|(one, form)| {
            let held = form.fields.iter().zip(&form.opened);
            let slots = one.slots.iter().zip(held);
            slots.filter_map(|(slot, ((_, edit), opened))| {
                let typed = edit.text.trim();
                let edited = if slot.secret {
                    !typed.is_empty()
                } else {
                    typed != opened.trim()
                };
                edited.then_some((slot.key, typed))
            })
        })
    }

    fn fields_to_send(&self) -> Vec<(&'static str, String)> {
        let edited = self.edited_fields();
        edited.map(|(key, value)| (key, value.to_owned())).collect()
    }

    fn send_fields(&mut self, one: &'static Fielded, typed: &[(&'static str, String)]) {
        let values: Vec<(&str, &str)> = typed
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        let call = trackers::set_fields(one.kind, &values);
        let secret = |key: &str| one.slots.iter().any(|slot| slot.secret && slot.key == key);
        let secrets: Vec<String> = typed
            .iter()
            .filter(|(key, _)| secret(key))
            .map(|(_, value)| value.clone())
            .collect();
        let Some(form) = &mut self.trackers.form else {
            return;
        };
        form.saving = true;
        form.problem = None;
        let serial = form.serial;
        let number = self.begin_change(one.label);
        self.call(call, move |main, answer| {
            main.token_saved(number, serial, one.label, &secrets, answer);
        });
    }

    /// Whether the pickers offer this host, once the server has said its settings.
    #[must_use]
    pub fn host_offered(&self, kind: &str) -> Option<bool> {
        let settings = self.server_config().settings();
        (!settings.is_null()).then(|| projects::offers(settings, kind))
    }

    /// The switch of this host was pressed and the server has not answered.
    #[must_use]
    pub fn offering(&self, kind: &str) -> bool {
        self.trackers.offering.iter().any(|one| one.0 == kind)
    }

    pub fn set_offered(&mut self, kind: &str, label: &str, on: bool) {
        if self.offering(kind) || !self.may_write_tokens() {
            return;
        }
        let (kind, label) = (kind.to_owned(), label.to_owned());
        self.trackers.offering.push((kind.clone(), label.clone()));
        self.call(trackers::offer(&kind, on), move |main, answer| {
            main.trackers.offering.retain(|one| one.0 != kind);
            let words = match answer {
                Ok(settings) => return main.settings_saved(settings),
                Err(refusal) if lost(&refusal) => {
                    format!("No answer from the server: {label} may have been switched.")
                }
                Err(refusal) => {
                    let why = trackers::why(&refusal, "");
                    format!("{label} was not switched: {why}")
                }
            };
            main.notify(Notice::error(words));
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
        secrets: &[String],
        answer: Result<Value, Refusal>,
    ) {
        self.trackers.sending.retain(|one| one.0 != number);
        let never_sent = answer.as_ref().is_err_and(Refusal::never_sent);
        let failed = answer.err().map(|refusal| {
            if lost(&refusal) {
                "No answer from the server: the token may have been saved.".to_owned()
            } else {
                let said = trackers::why(&refusal, "");
                secrets.iter().fold(said, |said, one| scrubbed(&said, one))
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
                    form.taken(secrets);
                    // The settings say from here on what the host has.
                    form.picked = None;
                    self.reseed_forge_source();
                }
            }
            (None, why) => {
                self.kept_answered(serial, secrets, why.as_ref());
                if let Some(why) = why {
                    self.notify(Notice::error(format!("{name}: {why}")));
                }
            }
        }
        // Whatever it said, what the server has now is looked up.
        if !never_sent {
            self.after_a_change();
        }
    }

    /// The answer to a save of a row that is not the open one.
    fn kept_answered(&mut self, serial: u64, secrets: &[String], failed: Option<&String>) {
        let kept = &mut self.trackers.kept;
        let Some(at) = kept.iter().position(|one| one.serial == serial) else {
            return;
        };
        if failed.is_none() && matches!(kept[at].of, Target::Add(_)) {
            kept.remove(at);
            return;
        }
        let form = &mut kept[at];
        form.saving = false;
        form.problem = failed.cloned();
        if failed.is_none() {
            form.taken(secrets);
            form.picked = None;
        }
    }

    fn after_a_change(&mut self) {
        self.each_pane(|main| main.links.forget_trackers());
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
        self.each_pane(|main| main.links.forget_trackers());
        // Changes may have been made while the connection was down.
        self.trackers.stale = true;
        self.trackers.unread = true;
        if self.trackers.shown {
            // The session may be another one by now.
            self.check_may_write_trackers();
            self.scan_anew();
            self.read_accounts();
            self.read_settings_again();
        } else if self.own_settings_page() == Some(Page::Projects)
            && let Some(project) = self.project_page().map(|(_, one)| one.id.clone())
        {
            self.look_up_project_account(&project);
        }
    }

    fn check_may_write_trackers(&mut self) {
        if self.trackers.checking {
            return;
        }
        self.trackers.checking = true;
        self.with_session(|main, session| {
            main.trackers.checking = false;
            // A check that failed says nothing: the next settings ask again.
            if let Some(session) = session {
                main.may_write_trackers(Some(usage::may_write_settings(&session)));
            }
        });
    }

    /// What the server said this session may do. Scenes give their own.
    pub fn may_write_trackers(&mut self, may: Option<bool>) {
        if self.trackers.shown {
            self.trackers.may_write = may;
        }
    }

    #[must_use]
    pub fn may_write_tokens(&self) -> bool {
        self.trackers.may_write == Some(true)
    }

    /// New settings: what was not edited in an open form reads as what is saved now.
    pub(crate) fn trackers_follow_settings(&mut self) {
        if self.trackers.shown && self.trackers.may_write.is_none() {
            self.check_may_write_trackers();
        }
        let Some(Form {
            of: Target::Host(kind),
            ..
        }) = &self.trackers.form
        else {
            return;
        };
        let Some(one) = trackers::fielded(kind) else {
            return;
        };
        let settings = self.server_config().settings();
        let saved: Vec<Option<String>> = one
            .slots
            .iter()
            .map(|slot| {
                let saved = trackers::saved_field(settings, one.kind, slot.key);
                (!slot.secret).then(|| saved.unwrap_or_default().to_owned())
            })
            .collect();
        let Some(form) = &mut self.trackers.form else {
            return;
        };
        let fields = form.fields.iter_mut().zip(&mut form.opened);
        for (((_, edit), opened), now) in fields.zip(saved) {
            let Some(now) = now else {
                continue;
            };
            if edit.text.trim() == opened.trim() {
                if edit.text != now {
                    *edit = TextEdit::new(now.clone());
                }
                *opened = now;
            } else if edit.text.trim() == now {
                *opened = now;
            }
        }
    }

    /// Why nothing of this kind is saved or removed now, in the words said beside the buttons. A
    /// tracker account also waits for the list from after a change: its row could be another key's
    /// by then. A host's token is named by its host, so it waits only for what is not answered.
    #[must_use]
    pub fn locked(&self, account: bool) -> Option<&'static str> {
        if self.trackers.may_write.is_none() {
            Some("Checking what this session may change…")
        } else if !self.may_write_tokens() {
            Some("This session may not change the server's settings.")
        } else if !self.trackers.sending.is_empty() {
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
        self.trackers.kept.clear();
        self.trackers.asked = None;
    }

    /// The connection of `old` was replaced: what it had sent is not answered here any more.
    pub(super) fn trackers_taken_over(&mut self, old: &State) {
        for (_, name) in &old.sending {
            let words = "the connection was replaced before the answer. The change may have been \
                         made.";
            self.notify(Notice::error(format!("{name}: {words}")));
        }
        for (_, label) in &old.offering {
            let words = "the connection was replaced before the answer. It may have been switched.";
            self.notify(Notice::error(format!("{label}: {words}")));
        }
    }

    fn still_there(&self, asked: &Removal) -> bool {
        match asked {
            Removal::Token { kind, host } => {
                let settings = self.server_config().settings();
                trackers::saved_hosts(settings, kind).contains(host)
            }
            Removal::Fields { kind, .. } => self.removal_of_fields(kind).as_ref() == Some(asked),
            Removal::Account { .. } => self
                .tracker_accounts()
                .unwrap_or_default()
                .iter()
                .any(|one| one.connected && Removal::of(one) == *asked),
        }
    }

    /// The removal of all that is saved of a host with fields, as it is now.
    #[must_use]
    pub fn removal_of_fields(&self, kind: &str) -> Option<Removal> {
        let one = trackers::fielded(kind)?;
        let settings = self.server_config().settings();
        let saved = |slot: &&Slot| trackers::saved_field(settings, one.kind, slot.key).is_some();
        let saved: Vec<&Slot> = one.slots.iter().filter(saved).collect();
        let plain = saved
            .iter()
            .filter(|slot| !slot.secret)
            .filter_map(|slot| trackers::saved_field(settings, one.kind, slot.key))
            .collect::<Vec<_>>()
            .join(", ");
        (!saved.is_empty()).then(|| Removal::Fields {
            kind: one.kind,
            keys: saved.iter().map(|slot| slot.key).collect(),
            plain,
        })
    }

    pub fn ask_forget(&mut self, removal: Removal) {
        if self.locked(removal.is_account()).is_some() || self.removal_managed(&removal).is_some() {
            return;
        }
        self.trackers.asked = Some(removal);
    }

    /// Why the policy keeps what the open form of a host would save.
    #[must_use]
    pub fn form_managed(&self) -> Option<String> {
        match &self.trackers.form.as_ref()?.of {
            Target::Host(kind) => self.hosts_managed(kind),
            _ => None,
        }
    }

    #[must_use]
    pub fn removal_managed(&self, removal: &Removal) -> Option<String> {
        match removal {
            Removal::Token { kind, .. } | Removal::Fields { kind, .. } => self.hosts_managed(kind),
            Removal::Account { .. } => None,
        }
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
            || (yes && self.removal_managed(about).is_some())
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
            Removal::Fields { kind, keys, .. } => {
                let empty: Vec<(&str, &str)> = keys.iter().map(|key| (*key, "")).collect();
                trackers::set_fields(kind, &empty)
            }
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
            Removal::Fields { kind, keys, plain } => {
                let Some(one) = trackers::fielded(kind) else {
                    return (*kind).to_owned();
                };
                let what: Vec<&str> = one
                    .slots
                    .iter()
                    .filter(|slot| slot.secret && keys.contains(&slot.key))
                    .map(|slot| slot.label)
                    .collect();
                let what = match what.is_empty() {
                    true => "settings".to_owned(),
                    false => what.join(" and ").to_lowercase().replace("api ", "API "),
                };
                let mut words = format!("the saved {} {what}", one.label);
                if !plain.is_empty() {
                    words = format!("{words} ({plain})");
                }
                words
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

/// `said` without `secret`, also as JSON writes it.
fn scrubbed(said: &str, secret: &str) -> String {
    if secret.is_empty() {
        return said.to_owned();
    }
    let written = Value::from(secret).to_string();
    said.replace(secret, "…")
        .replace(written.trim_matches('"'), "…")
}

/// The call went out and was not answered: it may have been done.
fn lost(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && !refusal.never_sent()
}
