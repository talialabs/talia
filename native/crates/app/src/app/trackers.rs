//! Settings → Source control: what the server says of its tools, hosts and tracker accounts, the one
//! form that is open, and the question before a token or an account is taken away.
//!
//! A typed token lives in the form's hidden field. It leaves it for the server's call and nowhere
//! else, and goes with the form.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Refusal;
use talia_native_client::trackers::{self, Account, Keyed, Tool};

use super::Main;
use super::settings::Page;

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
    },
}

impl Removal {
    #[must_use]
    pub fn of(account: &Account) -> Self {
        Self::Account {
            tracker: account.tracker.clone(),
            id: account.id.clone(),
            who: account.account.clone().unwrap_or_default(),
        }
    }

    /// The thing's name in an element's key.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Token { kind, host } => format!("token:{kind}:{host}"),
            Self::Account { tracker, id, who } => {
                format!(
                    "account:{tracker}:{}:{who}",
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
    /// Why something was not done whose form is not on screen.
    problem: Option<String>,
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
        self.trackers.problem = None;
        if shown {
            self.scan_tools();
            self.read_accounts();
        }
    }

    pub fn scan_tools(&mut self) {
        if self.trackers.scanning {
            return;
        }
        self.trackers.scanning = true;
        self.trackers.tools_problem = None;
        self.call(trackers::discover(), |main, answer| {
            main.trackers.scanning = false;
            match answer {
                Ok(found) => main.trackers.tools = Some(trackers::tools(&found)),
                Err(refusal) => main.trackers.tools_problem = Some(trackers::why(&refusal, "")),
            }
        });
    }

    pub fn read_accounts(&mut self) {
        self.trackers.accounts_problem = None;
        self.call(trackers::list(), |main, answer| match answer {
            Ok(found) => {
                main.trackers.accounts = Some(trackers::accounts(&found));
                // A question about an account that is gone does not come back with it.
                if main.forget_asked().is_none() {
                    main.trackers.asked = None;
                }
            }
            Err(refusal) => main.trackers.accounts_problem = Some(trackers::why(&refusal, "")),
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
    pub fn trackers_problem(&self) -> Option<&str> {
        self.trackers.problem.as_deref()
    }

    #[must_use]
    pub fn tracker_form(&self) -> Option<&Form> {
        self.trackers.form.as_ref()
    }

    /// The form's field: the token, the host, or one of the tracker's own by its place.
    pub fn tracker_token_mut(&mut self) -> Option<&mut TextEdit> {
        self.trackers.form.as_mut().map(|form| &mut form.token)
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
        self.trackers.problem = None;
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
            fields,
            saving: false,
            problem: None,
        });
    }

    /// Sends the typed token; the field is empty from here on.
    pub fn save_token(&mut self) {
        let Some(form) = &mut self.trackers.form else {
            return;
        };
        let token = form.token.text.trim().to_owned();
        if form.saving || token.is_empty() {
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
                (
                    trackers::set_token(kind, &host, &token),
                    keyed.label.to_owned(),
                )
            }
            Target::Account(key) | Target::Add(key) => {
                let add = matches!(form.of, Target::Add(_));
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
        self.call(call, move |main, answer| {
            main.token_saved(serial, &name, &token, answer);
        });
    }

    fn token_saved(
        &mut self,
        serial: u64,
        name: &str,
        token: &str,
        answer: Result<Value, Refusal>,
    ) {
        let failed = answer.err().map(|refusal| trackers::why(&refusal, token));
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
                }
            }
            (None, Some(why)) => self.trackers.problem = Some(format!("{name}: {why}")),
            (None, None) => {}
        }
        if failed.is_none() {
            self.after_a_change();
        }
    }

    fn after_a_change(&mut self) {
        if self.trackers.shown {
            self.scan_tools();
            self.read_accounts();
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
        self.trackers.problem = None;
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
        if self.trackers.asked.as_ref() != Some(about) {
            return;
        }
        self.trackers.asked = None;
        if !yes || !self.still_there(about) {
            return;
        }
        let (call, name) = match about {
            Removal::Token { kind, host } => (trackers::set_token(kind, host, ""), host.clone()),
            Removal::Account { tracker, id, who } => {
                (trackers::disconnect(tracker, id.as_deref()), who.clone())
            }
        };
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.after_a_change(),
            Err(refusal) => {
                let why = trackers::why(&refusal, "");
                main.trackers.problem = Some(format!("Could not remove {name}: {why}"));
            }
        });
    }

    /// The hosts of this kind with a saved token.
    #[must_use]
    pub fn saved_hosts(&self, keyed: &Keyed) -> Vec<String> {
        trackers::saved_hosts(self.server_config().settings(), keyed.kind)
    }
}
