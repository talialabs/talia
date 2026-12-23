//! What agents are given: MCP servers: the state of Settings, Tools, and what changes it.
//!
//! A sensitive value the user types is in a secure field of [`Editor`] and goes from there into one
//! `server.updateSettings`, nowhere else. Nothing here that holds one is `Debug`.

mod attention;

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::sign_in::is_web_address;
use talia_native_client::tools::{
    self, Form, Found, Held, Kind, Listed, Problem, Session, SignIn as SignInState, Variable,
};
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::Main;
use super::notices::Notice;
use super::settings::Page;

pub use attention::Own;

const CHANGED: &str = "This server was changed elsewhere. Close this and open it again.";

fn not_saved(name: &str) -> String {
    format!("Couldn't save {name}.")
}

/// The dialog of a server: added by hand, edited, or taken from an agent's config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Add,
    Edit(String),
    /// With the agent's settings that talia keeps no place for.
    Take {
        name: String,
        dropped: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Command,
    Args,
    Url,
    ClientId,
    ClientSecret,
    Issuer,
    TokenEndpoint,
    /// The name of the variable or header with this id.
    VariableName(u64),
    VariableValue(u64),
}

/// A variable or header of the dialog.
pub struct Row {
    pub id: u64,
    pub name: TextEdit,
    pub value: TextEdit,
    pub sensitive: bool,
    saved_as: Option<String>,
    retype: bool,
}

impl Row {
    /// A saved secret that was not replaced; the value is not here.
    #[must_use]
    pub fn keeps_saved(&self) -> bool {
        self.saved_as.is_some() && self.value.text.is_empty()
    }
}

/// An empty field, masked or not.
fn field(text: &str, secret: bool) -> TextEdit {
    let edit = TextEdit::new(text);
    if secret { edit.secure() } else { edit }
}

pub struct Editor {
    /// Which dialog an answer belongs to.
    session: u64,
    pub mode: Mode,
    pub kind: Kind,
    name: TextEdit,
    command: TextEdit,
    args: TextEdit,
    saved_args: Option<Vec<String>>,
    url: TextEdit,
    pub rows: Vec<Row>,
    pub manual: bool,
    client_id: TextEdit,
    client_secret: TextEdit,
    pub secret_saved: bool,
    pub retype_secret: bool,
    issuer: TextEdit,
    token_endpoint: TextEdit,
    /// The switch of the server being edited or taken over.
    enabled: bool,
    /// The transport of the server being edited, as the dialog was opened with it.
    opened: Value,
    /// The address the server was saved with: a new one strands its sign-in.
    address: Option<String>,
    next_row: u64,
    /// A save was asked for: what stops one is said from then on.
    attempted: bool,
    pub saving: bool,
    pub failure: Option<String>,
    /// The server was removed elsewhere while this is open; saving would bring it back.
    pub removed: bool,
}

impl Editor {
    fn new(session: u64, mode: Mode, form: Form, enabled: bool) -> Self {
        let address = (form.kind == Kind::Url).then(|| form.url.clone());
        let mut editor = Self {
            session,
            mode,
            kind: form.kind,
            name: field(&form.name, false),
            command: field(&form.command, false),
            args: field(&form.args, false),
            saved_args: form.saved_args,
            url: field(&form.url, false),
            rows: Vec::new(),
            manual: form.manual,
            client_id: field(&form.client_id, false),
            client_secret: field(&form.client_secret, true),
            secret_saved: form.secret_saved,
            retype_secret: false,
            issuer: field(&form.issuer, false),
            token_endpoint: field(&form.token_endpoint, false),
            enabled,
            opened: Value::Null,
            address,
            next_row: 0,
            attempted: false,
            saving: false,
            failure: None,
            removed: false,
        };
        for variable in form.variables {
            editor.push(variable);
        }
        editor
    }

    fn push(&mut self, variable: Variable) {
        self.next_row += 1;
        self.rows.push(Row {
            id: self.next_row,
            name: field(&variable.name, false),
            value: field(&variable.value, variable.sensitive),
            sensitive: variable.sensitive,
            saved_as: variable.saved_as,
            retype: variable.retype,
        });
    }

    #[must_use]
    pub fn edit(&self, which: Field) -> Option<&TextEdit> {
        let row = |id| self.rows.iter().find(|row| row.id == id);
        Some(match which {
            Field::Name => &self.name,
            Field::Command => &self.command,
            Field::Args => &self.args,
            Field::Url => &self.url,
            Field::ClientId => &self.client_id,
            Field::ClientSecret => &self.client_secret,
            Field::Issuer => &self.issuer,
            Field::TokenEndpoint => &self.token_endpoint,
            Field::VariableName(id) => &row(id)?.name,
            Field::VariableValue(id) => &row(id)?.value,
        })
    }

    pub fn edit_mut(&mut self, which: Field) -> Option<&mut TextEdit> {
        if let Field::VariableName(id) | Field::VariableValue(id) = which {
            let row = self.rows.iter_mut().find(|row| row.id == id)?;
            return Some(if matches!(which, Field::VariableName(_)) {
                &mut row.name
            } else {
                &mut row.value
            });
        }
        Some(match which {
            Field::Name => &mut self.name,
            Field::Command => &mut self.command,
            Field::Args => &mut self.args,
            Field::Url => &mut self.url,
            Field::ClientId => &mut self.client_id,
            Field::ClientSecret => &mut self.client_secret,
            Field::Issuer => &mut self.issuer,
            Field::TokenEndpoint => &mut self.token_endpoint,
            Field::VariableName(_) | Field::VariableValue(_) => return None,
        })
    }

    /// What the fields hold.
    #[must_use]
    pub fn form(&self) -> Form {
        Form {
            name: self.name.text.clone(),
            kind: self.kind,
            command: self.command.text.clone(),
            args: self.args.text.clone(),
            saved_args: self.saved_args.clone(),
            url: self.url.text.clone(),
            variables: self
                .rows
                .iter()
                .map(|row| Variable {
                    name: row.name.text.clone(),
                    value: row.value.text.clone(),
                    sensitive: row.sensitive,
                    saved_as: row.saved_as.clone(),
                    retype: row.retype,
                })
                .collect(),
            manual: self.manual,
            client_id: self.client_id.text.clone(),
            client_secret: self.client_secret.text.clone(),
            secret_saved: self.secret_saved,
            retype_secret: self.retype_secret,
            issuer: self.issuer.text.clone(),
            token_endpoint: self.token_endpoint.text.clone(),
        }
    }

    /// Gives up the saved secrets that are not in `transport`: sent as kept, the server would
    /// store them empty.
    fn meet(&mut self, transport: &Value) {
        let there = tools::form("", Some(transport));
        for row in &mut self.rows {
            let held = |one: &Variable| one.saved_as == row.saved_as;
            if row.keeps_saved() && !there.variables.iter().any(held) {
                row.saved_as = None;
                row.retype = true;
            }
        }
        if self.secret_saved && self.client_secret.text.is_empty() && !there.secret_saved {
            self.secret_saved = false;
            self.retype_secret = true;
        }
    }

    /// After a lost answer the save may have been done, and then a secret it moved to a new name is
    /// no longer under the old one.
    fn forget_moved(&mut self) {
        for row in &mut self.rows {
            if row.keeps_saved() && row.saved_as.as_deref() != Some(row.name.text.trim()) {
                row.saved_as = None;
                row.retype = true;
            }
        }
    }

    /// Empties the secret fields after their values went to the server and the save did not end
    /// well. A saved secret that was being replaced must be typed again: left empty it would keep
    /// the old one, without saying so.
    fn forget_typed(&mut self) {
        for row in &mut self.rows {
            if row.sensitive && !row.value.text.is_empty() {
                row.value.replace_text("");
                row.saved_as = None;
                row.retype = true;
            }
        }
        if !self.client_secret.text.is_empty() {
            self.client_secret.replace_text("");
            self.secret_saved = false;
            self.retype_secret = true;
        }
    }
}

/// The question before a server is removed.
pub struct Removal {
    pub name: String,
    /// What it takes out: the environment's server, a project's, or an agent's for talia.
    pub held: Held,
    /// The folder of the project whose server it is.
    pub folder: Option<String>,
    pub busy: bool,
}

/// Where a sign-in stands.
pub enum Step {
    Starting,
    /// The page to approve on; its address is being asked for.
    Ready(String),
    Finishing(String),
    Failed {
        page: Option<String>,
        why: String,
    },
}

/// Who a sign-in is made by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signer {
    /// talia, for a server of the environment or of this project.
    Gateway(Option<String>),
    /// The agent of the session that found it needs one.
    Session(Session),
}

pub struct SigningIn {
    pub server: String,
    pub signer: Signer,
    pub step: Step,
    /// The address the browser ended on, to paste.
    pub callback: TextEdit,
}

impl SigningIn {
    /// The page to approve on, once there is one.
    #[must_use]
    pub fn page(&self) -> Option<&str> {
        match &self.step {
            Step::Ready(page) | Step::Finishing(page) => Some(page),
            Step::Failed { page, .. } => page.as_deref(),
            Step::Starting => None,
        }
    }
}

#[derive(Default)]
pub struct State {
    /// The list as last heard; none until then.
    servers: Option<Vec<Listed>>,
    list_lost: Option<String>,
    /// The number of the request for the list that is under way.
    checking: Option<u64>,
    /// What of the settings the list was asked for: another one is asked about again.
    asked_for: Option<(Value, Value)>,
    found: Option<Vec<Found>>,
    found_lost: Option<String>,
    reading_found: bool,
    /// The agent whose servers are shown; none shows all.
    pub filter: Option<String>,
    pub filter_open: bool,
    editor: Option<Box<Editor>>,
    removal: Option<Removal>,
    signing_in: Option<SigningIn>,
    /// The projects' own servers as last heard, by project.
    projects: BTreeMap<String, Own>,
    /// The servers being signed out of, each with its project when it is one's own.
    signing_out: HashSet<(Option<String>, String)>,
    /// The remembered approvals are unfolded.
    approvals_open: bool,
    /// A server just added at an address: its sign-in starts once the list offers one.
    sign_in_next: Option<String>,
    /// Numbers dialogs, requests of the list and sign-in attempts.
    last: u64,
    /// Numbers the sign-in attempts, so that a late answer changes nothing.
    attempt: u64,
}

impl State {
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }
}

impl Main {
    fn on_tools_page(&self) -> bool {
        self.settings_page() == Some(Page::Tools)
    }

    /// Asks for what the page shows, and forgets it all, typed values too, when the page goes.
    pub(super) fn sync_tools(&mut self) {
        if !self.on_tools_page() {
            let last = self.tools.last;
            let attempt = self.tools.attempt;
            self.tools = State {
                last,
                attempt: attempt + 1,
                ..State::default()
            };
            return;
        }
        if !self.server_config().loaded() {
            return;
        }
        let settings = self.server_config().settings();
        let now = (
            settings["mcpServers"].clone(),
            settings["mcpGatewayEnabled"].clone(),
        );
        let configs = tools::configs(settings);
        let projects = attention::own_servers(settings);
        if let Some(editor) = &mut self.tools.editor
            && let Mode::Edit(name) = &editor.mode
            && !configs.contains_key(name)
        {
            editor.removed = true;
        }
        if self.tools.asked_for.as_ref() != Some(&now) {
            self.tools.asked_for = Some(now);
            self.check_servers();
        }
        self.sync_project_servers(projects);
        if self.tools.found.is_none()
            && !self.tools.reading_found
            && self.tools.found_lost.is_none()
        {
            self.read_agent_servers();
        }
    }

    /// Asks for the list; also "Check again" and "Try again".
    pub fn check_servers(&mut self) {
        if !self.on_tools_page() {
            return;
        }
        let number = self.tools.number();
        self.tools.checking = Some(number);
        self.tools.list_lost = None;
        self.call(tools::servers(), move |main, answer| {
            if main.tools.checking != Some(number) {
                return;
            }
            main.tools.checking = None;
            match answer {
                Ok(answer) => main.set_servers(&answer),
                Err(refusal) => main.tools.list_lost = Some(refusal.text),
            }
        });
    }

    /// An answer of the list. Scenes give their own.
    pub fn set_servers(&mut self, answer: &Value) {
        let servers = tools::listed(answer);
        let next = self.tools.sign_in_next.as_deref();
        let next = next.and_then(|name| servers.iter().find(|one| one.name == name));
        let next = next.map(|one| (one.name.clone(), one.offers_sign_in()));
        self.tools.servers = Some(servers);
        self.tools.checking = None;
        if let Some((name, offers)) = next {
            self.tools.sign_in_next = None;
            // It takes nothing's place; the row keeps its button.
            let free = self.tools.signing_in.is_none()
                && self.tools.editor.is_none()
                && self.tools.removal.is_none();
            if offers && free {
                self.begin_sign_in(&name);
            }
        }
    }

    pub fn read_agent_servers(&mut self) {
        self.tools.reading_found = true;
        self.tools.found_lost = None;
        self.call(tools::agent_servers(), |main, answer| {
            if !main.tools.reading_found {
                return;
            }
            main.tools.reading_found = false;
            match answer {
                Ok(answer) => main.set_agent_servers(&answer),
                Err(refusal) => main.tools.found_lost = Some(refusal.text),
            }
        });
    }

    /// An answer about the agents' own servers. Scenes give their own.
    pub fn set_agent_servers(&mut self, answer: &Value) {
        self.tools.found = Some(tools::found(answer));
    }

    #[must_use]
    pub fn mcp_servers(&self) -> Option<&[Listed]> {
        self.tools.servers.as_deref()
    }

    #[must_use]
    pub fn mcp_list_lost(&self) -> Option<&str> {
        self.tools.list_lost.as_deref()
    }

    #[must_use]
    pub fn checking_servers(&self) -> bool {
        self.tools.checking.is_some()
    }

    #[must_use]
    pub fn agent_servers(&self) -> Option<&[Found]> {
        self.tools.found.as_deref()
    }

    #[must_use]
    pub fn agent_servers_lost(&self) -> Option<&str> {
        self.tools.found_lost.as_deref()
    }

    #[must_use]
    pub fn agent_filter(&self) -> Option<&str> {
        self.tools.filter.as_deref()
    }

    #[must_use]
    pub fn agent_filter_open(&self) -> bool {
        self.tools.filter_open
    }

    pub fn toggle_agent_filter(&mut self) {
        self.tools.filter_open = !self.tools.filter_open;
    }

    pub fn close_agent_filter(&mut self) {
        self.tools.filter_open = false;
    }

    /// Shows the servers of one agent (its driver), or of all.
    pub fn filter_agent_servers(&mut self, driver: Option<&str>) {
        self.tools.filter = driver.map(str::to_owned);
        self.tools.filter_open = false;
    }

    fn server_names(&self) -> BTreeSet<String> {
        let settings = self.server_config().settings();
        tools::configs(settings).keys().cloned().collect()
    }

    // ---- the dialog ----

    #[must_use]
    pub fn mcp_editor(&self) -> Option<&Editor> {
        self.tools.editor.as_deref()
    }

    pub fn mcp_editor_mut(&mut self) -> Option<&mut Editor> {
        self.tools.editor.as_deref_mut()
    }

    fn open_editor(&mut self, mode: Mode, form: Form, enabled: bool) {
        let session = self.tools.number();
        self.tools.editor = Some(Box::new(Editor::new(session, mode, form, enabled)));
    }

    /// Why the managed policy keeps the setting at `path` as it is.
    #[must_use]
    pub fn mcp_managed(&self, path: &str) -> Option<String> {
        tools::managed(self.server_config().value(), path)
    }

    /// Why the managed policy forbids a new server.
    #[must_use]
    pub fn mcp_add_managed(&self) -> Option<String> {
        tools::managed_adding(self.server_config().value())
    }

    fn server_managed(&self, name: &str) -> bool {
        self.mcp_managed(&format!("mcpServers.{name}")).is_some()
    }

    /// "Add server". Not before the settings say which names are taken.
    pub fn add_mcp_server(&mut self) {
        if !self.server_config().loaded() || self.mcp_add_managed().is_some() {
            return;
        }
        self.open_editor(Mode::Add, tools::form("", None), true);
    }

    pub fn edit_mcp_server(&mut self, name: &str) {
        if self.server_managed(name) {
            return;
        }
        let configs = tools::configs(self.server_config().settings());
        let Some(config) = configs.get(name) else {
            return;
        };
        let form = tools::form(name, Some(&config["transport"]));
        let enabled = tools::switched_on(config);
        self.open_editor(Mode::Edit(name.to_owned()), form, enabled);
        if let Some(editor) = &mut self.tools.editor {
            editor.opened = config["transport"].clone();
        }
    }

    /// "Add" of a server found in an agent: the dialog, filled with what the agent has. Nothing is
    /// added until it is saved.
    pub fn take_agent_server(&mut self, at: usize) {
        if !self.server_config().loaded() || self.mcp_add_managed().is_some() {
            return;
        }
        let taken = self.server_names();
        let Some(found) = self.tools.found.as_ref().and_then(|all| all.get(at)) else {
            return;
        };
        if found.transport.is_none() {
            return;
        }
        let name = tools::suggest_name(&found.name, &taken);
        let form = tools::form(&name, found.transport.as_ref());
        let mode = Mode::Take {
            name: found.name.clone(),
            dropped: found.dropped.clone(),
        };
        let enabled = found.enabled();
        self.open_editor(mode, form, enabled);
    }

    pub fn close_mcp_editor(&mut self) {
        self.tools.editor = None;
    }

    /// Command or address, for a server being added.
    pub fn choose_mcp_kind(&mut self, kind: Kind) {
        if let Some(editor) = &mut self.tools.editor
            && editor.mode == Mode::Add
        {
            editor.kind = kind;
        }
    }

    pub fn register_mcp_client(&mut self, manual: bool) {
        if let Some(editor) = &mut self.tools.editor {
            editor.manual = manual;
        }
    }

    pub fn add_mcp_variable(&mut self) {
        if let Some(editor) = &mut self.tools.editor {
            editor.push(Variable::default());
        }
    }

    pub fn remove_mcp_variable(&mut self, id: u64) {
        if let Some(editor) = &mut self.tools.editor {
            editor.rows.retain(|row| row.id != id);
        }
    }

    /// The "Secret" box of a variable. Unticked, what was typed goes, so that nothing typed as a
    /// secret is ever shown.
    pub fn toggle_mcp_secret(&mut self, id: u64) {
        let Some(editor) = &mut self.tools.editor else {
            return;
        };
        let Some(row) = editor.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        // A saved secret becomes plain text only once its value is typed again.
        if row.keeps_saved() {
            return;
        }
        row.sensitive = !row.sensitive;
        // Unticked, a saved secret is not kept: the plain value is typed.
        if !row.sensitive && row.saved_as.take().is_some() {
            row.retype = true;
        }
        row.value = if row.sensitive {
            field(&row.value.text, true)
        } else {
            row.value.replace_text("");
            field("", false)
        };
    }

    /// Saves no client secret, for a client that has none.
    pub fn leave_out_mcp_client_secret(&mut self) {
        if let Some(editor) = &mut self.tools.editor {
            editor.client_secret.replace_text("");
            editor.retype_secret = false;
        }
    }

    /// What stops the dialog's save, once one was asked for.
    #[must_use]
    pub fn mcp_problem(&self) -> Option<Problem> {
        let editor = self.tools.editor.as_deref()?;
        editor.attempted.then(|| self.draft_problem(editor))?
    }

    fn draft_problem(&self, editor: &Editor) -> Option<Problem> {
        let mut taken = self.server_names();
        if let Mode::Edit(name) = &editor.mode {
            taken.remove(name);
        }
        tools::problem(&editor.form(), &taken)
    }

    /// "Add server" or "Save" of the dialog. The dialog may be older than the settings, so an
    /// edit is held against what is there now.
    pub fn save_mcp_server(&mut self) {
        if !self.server_config().loaded() {
            return;
        }
        let configs = tools::configs(self.server_config().settings());
        let Some(editor) = &mut self.tools.editor else {
            return;
        };
        if editor.saving || editor.removed {
            return;
        }
        editor.attempted = true;
        editor.failure = None;
        if let Mode::Edit(name) = &editor.mode
            && let Some(now) = configs.get(name)
        {
            editor.meet(&now["transport"]);
            if now["transport"] != editor.opened {
                editor.failure = Some(CHANGED.to_owned());
                return;
            }
            editor.enabled = tools::switched_on(now);
        }
        let stopped = self.mcp_problem().is_some();
        let Some(editor) = self.tools.editor.as_mut().filter(|_| !stopped) else {
            return;
        };
        editor.saving = true;
        let form = editor.form();
        let name = form.name.trim().to_owned();
        let session = editor.session;
        let added = !matches!(editor.mode, Mode::Edit(_));
        let config = tools::config(&form, editor.enabled);
        let call = tools::save(&name, &config);
        let new_address = tools::address(&config).map(str::to_owned);
        // The sign-in belongs to the address: moved, the old one goes first.
        let moved = !added && editor.address.is_some() && editor.address != new_address;
        let saved = name.clone();
        let save = move |main: &mut Main| {
            let http = new_address.is_some();
            main.call(call, move |main, answer| {
                main.mcp_saved(session, &saved, added, added && http, answer);
            });
        };
        let old = match &editor.mode {
            Mode::Edit(old) if moved => Some(old.clone()),
            _ => None,
        };
        if let Some(old) = old {
            self.call(tools::sign_out(&old, None), move |main, answer| {
                match answer {
                    Ok(_) if main.editor_of(session).is_some() => save(main),
                    Ok(_) => main.settings_failed(not_saved(&name)),
                    // Nothing secret was sent: what was typed stays.
                    Err(refusal) => main.mcp_failed(session, &name, &refusal, false),
                }
            });
        } else {
            save(self);
        }
    }

    fn editor_of(&mut self, session: u64) -> Option<&mut Editor> {
        self.tools
            .editor
            .as_deref_mut()
            .filter(|editor| editor.session == session)
    }

    fn mcp_failed(&mut self, session: u64, name: &str, refusal: &Refusal, sent: bool) {
        let Some(editor) = self.editor_of(session) else {
            // The dialog is gone, and with it what was typed, so the server's words, which may
            // repeat it, are left out.
            self.settings_failed(not_saved(name));
            return;
        };
        editor.saving = false;
        editor.failure = Some(tools::without_secrets(&refusal.text, &editor.form()));
        if sent && !refusal.never_sent() {
            editor.forget_typed();
            if refusal.tag == NOT_REACHED {
                editor.forget_moved();
            }
        }
    }

    fn mcp_saved(
        &mut self,
        session: u64,
        name: &str,
        added: bool,
        signs_in: bool,
        answer: Result<Value, Refusal>,
    ) {
        match answer {
            Ok(settings) => {
                if self.editor_of(session).is_some() {
                    self.tools.editor = None;
                }
                if signs_in && self.on_tools_page() {
                    self.tools.sign_in_next = Some(name.to_owned());
                }
                let done = if added { "Added" } else { "Saved" };
                self.notify(Notice::success(format!("{done} {name}")));
                self.settings_saved(settings);
                if signs_in {
                    self.check_servers();
                }
            }
            Err(refusal) => self.mcp_failed(session, name, &refusal, true),
        }
    }

    // ---- switches and removing ----

    fn change_tools(&mut self, call: Call) {
        self.clear_settings_problem();
        self.call(call, |main, answer| match answer {
            Ok(settings) => main.settings_saved(settings),
            Err(refusal) => main.settings_failed(refusal.text),
        });
    }

    /// "Turn on" and "Turn off" of a server of the list.
    pub fn switch_mcp_server(&mut self, name: &str, on: bool) {
        if self.server_managed(name) {
            return;
        }
        let configs = tools::configs(self.server_config().settings());
        if let Some(config) = configs.get(name) {
            self.change_tools(tools::switch(name, config, on));
        }
    }

    /// "Turn on" of a server an agent configures itself.
    pub fn switch_agent_server_on(&mut self, name: &str) {
        if self.mcp_managed("disabledAgentMcpServers").is_some() {
            return;
        }
        self.change_tools(tools::switch_agent(name, true));
    }

    pub fn turn_mcp_gateway_on(&mut self) {
        self.change_tools(tools::turn_gateway_on());
    }

    /// The tools Codex may call without asking.
    #[must_use]
    pub fn codex_approvals(&self) -> Vec<tools::Approval> {
        tools::approvals(self.server_config().settings())
    }

    #[must_use]
    pub fn codex_approvals_open(&self) -> bool {
        self.tools.approvals_open
    }

    pub fn toggle_codex_approvals(&mut self) {
        self.tools.approvals_open = !self.tools.approvals_open;
    }

    /// "Revoke" of one approval, "Reset all" of every one.
    pub fn revoke_codex_approvals(&mut self, approvals: &[tools::Approval]) {
        self.change_tools(tools::revoke(approvals));
    }

    #[must_use]
    pub fn mcp_removal(&self) -> Option<&Removal> {
        self.tools.removal.as_ref()
    }

    /// The bin of a row: asks first.
    pub fn ask_remove_mcp_server(&mut self, name: &str) {
        if self.server_managed(name) {
            return;
        }
        let configs = tools::configs(self.server_config().settings());
        let Some(config) = configs.get(name) else {
            return;
        };
        let held = Held::Environment {
            http: tools::address(config).is_some(),
        };
        self.ask_mcp_removal(name, held, None);
    }

    fn ask_mcp_removal(&mut self, name: &str, held: Held, folder: Option<String>) {
        self.tools.removal = Some(Removal {
            name: name.to_owned(),
            held,
            folder,
            busy: false,
        });
    }

    pub fn keep_mcp_server(&mut self) {
        if self.tools.removal.as_ref().is_some_and(|one| !one.busy) {
            self.tools.removal = None;
        }
    }

    pub fn remove_mcp_server(&mut self) {
        let Some(removal) = self.tools.removal.as_mut().filter(|one| !one.busy) else {
            return;
        };
        removal.busy = true;
        let (name, held) = (removal.name.clone(), removal.held.clone());
        self.clear_settings_problem();
        let (call, signs_out) = match &held {
            Held::Environment { http } => (tools::remove(&name), http.then_some(None)),
            Held::Project { project, http } => (
                tools::remove_project(project, &name),
                http.then_some(Some(project.as_str())),
            ),
            Held::Agent => (tools::switch_agent(&name, false), None),
        };
        let removed = name.clone();
        let remove = move |main: &mut Main| {
            main.call(call, move |main, answer| match answer {
                Ok(settings) => {
                    main.close_removal(&removed);
                    main.settings_saved(settings);
                    main.notify(Notice::success(format!("Removed {removed}")));
                }
                Err(refusal) => main.removal_failed(&removed, &refusal),
            });
        };
        if let Some(project) = signs_out {
            let call = tools::sign_out_removing(&name, project);
            self.call(call, move |main, answer| {
                match answer {
                    // It was confirmed: it goes on, also when the page has closed.
                    Ok(_) => remove(main),
                    Err(refusal) => main.removal_failed(&name, &refusal),
                }
            });
        } else {
            remove(self);
        }
    }

    fn close_removal(&mut self, name: &str) {
        self.tools.removal.take_if(|one| one.name == name);
    }

    fn removal_failed(&mut self, name: &str, refusal: &Refusal) {
        self.close_removal(name);
        let said = Notice::error(format!("Couldn't remove {name}"));
        self.notify(said.text(refusal.text.clone()));
    }

    // ---- signing in ----

    #[must_use]
    pub fn mcp_sign_in(&self) -> Option<&SigningIn> {
        self.tools.signing_in.as_ref()
    }

    pub fn mcp_callback_mut(&mut self) -> Option<&mut TextEdit> {
        let signing_in = self.tools.signing_in.as_mut()?;
        Some(&mut signing_in.callback)
    }

    #[must_use]
    pub fn signing_out_of(&self, project: Option<&str>, name: &str) -> bool {
        let of = (project.map(str::to_owned), name.to_owned());
        self.tools.signing_out.contains(&of)
    }

    /// Whether the server's row offers "Sign in": it asks for one and it can be started.
    #[must_use]
    pub fn offers_mcp_sign_in(server: &Listed) -> bool {
        server.sign_in == SignInState::SignedOut && server.offers_sign_in()
    }

    pub fn begin_sign_in(&mut self, server: &str) {
        self.begin_sign_in_by(server, Signer::Gateway(None));
    }

    /// "Sign in" of a server one of whose sessions needs it: the agent signs in.
    pub fn begin_session_sign_in(&mut self, session: &Session, server: &str) {
        self.begin_sign_in_by(server, Signer::Session(session.clone()));
    }

    fn begin_sign_in_by(&mut self, server: &str, signer: Signer) {
        let call = match &signer {
            Signer::Gateway(project) => tools::sign_in_start(server, project.as_deref()),
            Signer::Session(session) => tools::session_sign_in_start(session, server),
        };
        self.tools.attempt += 1;
        let attempt = self.tools.attempt;
        self.tools.signing_in = Some(SigningIn {
            server: server.to_owned(),
            signer,
            step: Step::Starting,
            callback: TextEdit::new(""),
        });
        self.call(call, move |main, answer| {
            if main.tools.attempt != attempt {
                return;
            }
            let Some(signing_in) = &mut main.tools.signing_in else {
                return;
            };
            match answer {
                Err(refusal) => {
                    signing_in.step = Step::Failed {
                        page: None,
                        why: refusal.text,
                    };
                }
                Ok(answer) => match tools::authorization_url(&answer) {
                    // Already signed in.
                    None => main.signed_in(),
                    Some(page) if is_web_address(&page) => signing_in.step = Step::Ready(page),
                    Some(_) => {
                        signing_in.step = Step::Failed {
                            page: None,
                            why: "This sign-in link is not a web address, so it was not opened."
                                .to_owned(),
                        };
                    }
                },
            }
        });
    }

    /// The page the sign-in under way is approved on, as if the server had said it. For scenes.
    pub(crate) fn answer_mcp_sign_in(&mut self, page: &str) {
        if let Some(signing_in) = &mut self.tools.signing_in {
            signing_in.step = Step::Ready(page.to_owned());
        }
    }

    fn signed_in(&mut self) {
        if let Some(signing_in) = &self.tools.signing_in {
            let said = format!("Signed in to {}", signing_in.shown());
            self.notify(Notice::success(said));
        }
        self.close_mcp_sign_in();
        self.check_every_list();
    }

    /// The page did not open in the system's browser.
    pub fn mcp_page_not_opened(&mut self) {
        let Some(signing_in) = &mut self.tools.signing_in else {
            return;
        };
        if let Some(page) = signing_in.page().map(str::to_owned) {
            signing_in.step = Step::Failed {
                page: Some(page),
                why: "Could not open the sign-in page. Copy the link and open it in your browser."
                    .to_owned(),
            };
        }
    }

    /// "Finish sign-in". The pasted address holds a code that works once, so it leaves the field.
    pub fn finish_sign_in(&mut self) {
        let attempt = self.tools.attempt;
        let Some(signing_in) = &mut self.tools.signing_in else {
            return;
        };
        let callback = signing_in.callback.text.trim().to_owned();
        let finishing = matches!(signing_in.step, Step::Finishing(_));
        let Some(page) = signing_in.page().map(str::to_owned) else {
            return;
        };
        if callback.is_empty() || finishing {
            return;
        }
        signing_in.step = Step::Finishing(page.clone());
        let server = &signing_in.server;
        let call = match &signing_in.signer {
            Signer::Gateway(project) => {
                tools::sign_in_complete(server, project.as_deref(), &callback)
            }
            Signer::Session(session) => tools::session_sign_in_complete(session, server, &callback),
        };
        self.call(call, move |main, answer| {
            if main.tools.attempt != attempt {
                return;
            }
            let Some(signing_in) = &mut main.tools.signing_in else {
                return;
            };
            match answer {
                Ok(_) => main.signed_in(),
                Err(refusal) => {
                    if !refusal.never_sent() {
                        signing_in.callback.replace_text("");
                    }
                    signing_in.step = Step::Failed {
                        page: Some(page),
                        why: refusal.text.replace(&callback, "•••"),
                    };
                }
            }
        });
    }

    pub fn close_mcp_sign_in(&mut self) {
        self.tools.attempt += 1;
        self.tools.signing_in = None;
    }

    /// "Sign out" of a server of the environment's list, or of this project's.
    pub fn sign_out_mcp_server(&mut self, project: Option<&str>, name: &str) {
        let of = (project.map(str::to_owned), name.to_owned());
        if !self.tools.signing_out.insert(of.clone()) {
            return;
        }
        self.clear_settings_problem();
        let call = tools::sign_out(name, project);
        self.call(call, move |main, answer| {
            main.tools.signing_out.remove(&of);
            let server = &of.1;
            match answer {
                Ok(_) => {
                    main.notify(Notice::success(format!("Signed out of {server}")));
                    main.check_every_list();
                }
                Err(refusal) => {
                    let said = Notice::error(format!("Couldn't sign out of {server}"));
                    main.notify(said.text(refusal.text));
                }
            }
        });
    }
}

impl SigningIn {
    /// The server's name as the dialog says it.
    #[must_use]
    pub fn shown(&self) -> &str {
        match self.signer {
            Signer::Gateway(_) => &self.server,
            Signer::Session(_) => tools::server_shown(&self.server),
        }
    }
}
