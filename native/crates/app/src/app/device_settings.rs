//! Settings, Devices: the switches, the hosts reached over SSH and what can be asked of them.
//!
//! The switches are `device.configure`, the hosts are the setting `deviceHosts`, and everything
//! that reaches a machine (the check of a connection, a retry, an update of the tools) is the
//! server's doing. Every outcome is said by a notice of the server that was asked, so that it is
//! not lost with the page or by showing another server.

use std::collections::HashSet;

use rune::{TextEdit, WakeKey};
use serde_json::Value;
use talia_native_client::client::NOT_REACHED;
use talia_native_client::connection::State as Connection;
use talia_native_client::device_settings::{self as hosts, SshHost};
use talia_native_client::device_settings_clouds::Kind;
use talia_native_client::time::Millis;
use talia_native_client::{Refusal, usage};

use super::Main;
use super::device_settings_machines::{At, By, Listed, switch_of};
use super::notices::Notice;
use super::settings::Page;

/// Said when a change was sent and nothing came back.
pub const MAYBE_DONE: &str = "No answer came; it may have been done.";

/// How long after a question without an answer it is asked again.
const ASK_AGAIN: Millis = 3000;
pub(super) const WAKE: WakeKey = WakeKey::new(177);

/// A tool of the server's machine that has versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Hub,
    Agent,
}

impl Tool {
    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Hub => "hub",
            Self::Agent => "agent",
        }
    }

    /// The setting that its switch is.
    #[must_use]
    pub fn setting(self) -> &'static str {
        match self {
            Self::Hub => "enableDeviceSupport",
            Self::Agent => "enableAgentDeviceAccess",
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Hub => "Device hub",
            Self::Agent => "Agent device",
        }
    }
}

/// What is under way for the tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Working {
    Update(Tool),
    Check,
}

/// What a connection goes to: a check holds only while this is what was checked.
pub type Destination = (String, String, String);

/// The dialog that adds or edits a host.
pub struct Editor {
    /// Of this opening, so that a late answer is not taken for another's.
    pub(super) number: u64,
    /// The host as it was when the dialog opened; none for a new one.
    pub edited: Option<SshHost>,
    id: String,
    /// The one server that a save is for, where it is not all that the page is about.
    only: Option<At>,
    pub name: TextEdit,
    pub target: TextEdit,
    pub identity: TextEdit,
    pub port: TextEdit,
    /// Identity file and port are shown.
    pub options: bool,
    /// The last check that was asked for.
    pub(super) test: Option<u64>,
    pub saving: bool,
}

impl Editor {
    #[must_use]
    pub fn destination(&self) -> Destination {
        (
            self.target.text.trim().to_owned(),
            self.port.text.clone(),
            self.identity.text.trim().to_owned(),
        )
    }

    /// The host that the form says, or none while the server would not take it.
    #[must_use]
    pub fn host(&self) -> Option<SshHost> {
        hosts::written(
            &self.id,
            &self.name.text,
            &self.target.text,
            &self.identity.text,
            &self.port.text,
        )
    }
}

/// The page as it stands.
#[derive(Default)]
pub struct State {
    /// What the server said this session may do; none until it has.
    may_change: Option<bool>,
    checking: bool,
    /// The switch that waits for its answer.
    pub switching: Option<Tool>,
    /// The tool whose versions are shown.
    pub details: Option<Tool>,
    pub working: Option<Working>,
    /// Why the last update of a tool did not go through.
    pub failed_update: Option<(Tool, String)>,
    /// Hosts that are being tried again.
    pub retrying: HashSet<String>,
    /// A change of a list of hosts waits for its answer.
    pub writing: bool,
    /// The other servers the page is about, and what they are asked.
    pub(super) machines: super::device_settings_machines::State,
    /// Devices are being looked for.
    pub looking: bool,
    /// The host whose removal is asked about.
    removing: Option<String>,
    pub(super) removing_cloud: Option<(Kind, String)>,
    /// The question what the session may do got no answer on a connection that stands: when it
    /// is asked again, once the clock has said so.
    in_vain: Option<Option<Millis>>,
    pub editor: Option<Editor>,
    pub(super) cloud: Option<super::device_settings_clouds::CloudEditor>,
    pub(super) opened: u64,
}

/// Whether the request left and nothing came back, so that nobody knows what was done.
pub(super) fn unknown(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && !refusal.never_sent()
}

/// The title of a failure. It claims no outcome when the answer was lost.
pub(super) fn title_of(refusal: &Refusal, failed: String, subject: &str) -> String {
    if unknown(refusal) {
        format!("{subject}: no answer")
    } else {
        failed
    }
}

/// What was refused, or that nobody knows.
pub(super) fn why(refusal: &Refusal) -> String {
    if unknown(refusal) {
        MAYBE_DONE.to_owned()
    } else {
        talia_native_client::commits::refusal_words(refusal)
    }
}

impl Main {
    fn device_setting(&self, key: &str) -> &Value {
        &self.server_config().settings()[key]
    }

    #[must_use]
    pub fn device_hub_on(&self) -> bool {
        *self.device_setting(Tool::Hub.setting()) == true
    }

    #[must_use]
    pub fn agent_device_access(&self) -> bool {
        *self.device_setting(Tool::Agent.setting()) == true
    }

    #[must_use]
    pub fn device_hosts(&self) -> Vec<SshHost> {
        let listed = hosts::listed(self.server_config().settings());
        listed.iter().filter_map(SshHost::read).collect()
    }

    /// Why the managed policy keeps a setting as it is.
    #[must_use]
    pub fn device_lock(&self, key: &str) -> Option<String> {
        talia_native_client::tools::managed(self.server_config().value(), key)
    }

    /// Whether the session may change settings.
    #[must_use]
    pub fn changes_devices(&self) -> bool {
        self.device_settings.may_change == Some(true)
    }

    /// Another session may have answered the connection: ask again what it may do.
    pub(super) fn device_settings_reconnected(&mut self) {
        self.device_settings.may_change = None;
        self.device_settings.in_vain = None;
        self.sync_device_settings();
    }

    /// Asks again when the moment has come. Says when to be woken for it.
    pub(super) fn ask_rights_again(&mut self, now: Millis) -> Option<Millis> {
        let at = *self.device_settings.in_vain?.get_or_insert(now + ASK_AGAIN);
        self.device_settings.in_vain = Some(Some(at));
        if now < at {
            return Some(at);
        }
        self.device_settings.in_vain = None;
        self.sync_device_settings();
        None
    }

    /// Asks what this session may do, on each opening of the page and until the server has said.
    pub(super) fn sync_device_settings(&mut self) {
        if self.own_settings_page() != Some(Page::Devices) {
            self.device_settings.editor = None;
            self.drop_cloud_editor();
            self.device_settings.removing = None;
            self.device_settings.removing_cloud = None;
            self.device_settings.may_change = None;
            self.device_settings.in_vain = None;
            self.leave_device_machines();
            return;
        }
        let state = &self.device_settings;
        if state.may_change.is_some() || state.checking || state.in_vain.is_some() {
            return;
        }
        self.device_settings.checking = true;
        self.with_session(|main, session| {
            main.device_settings.checking = false;
            // A check that failed says nothing: it is asked again in a moment, or with the next
            // connection.
            let connected = matches!(main.view.connection, Connection::Connected { .. });
            main.device_settings.in_vain = (session.is_none() && connected).then_some(None);
            main.may_change_devices(session.as_ref().map(usage::may_write_settings));
        });
    }

    /// Whether the server has said what this session may do.
    #[must_use]
    pub fn device_settings_answered(&self) -> bool {
        self.device_settings.may_change.is_some()
    }

    /// What the server said this session may do. Scenes give their own.
    pub fn may_change_devices(&mut self, may: Option<bool>) {
        self.device_settings.may_change = may;
    }

    pub(super) fn say_refused(&mut self, title: impl Into<String>, words: impl Into<String>) {
        self.notify(Notice::error(title).text(words));
    }

    /// Turns the device hub or the agents' access to it on or off, as the switch that was pressed
    /// showed it.
    pub fn switch_devices(&mut self, tool: Tool, on: bool) {
        let (call, subject) = switch_of(tool, on);
        if !self.changes_devices()
            || self.device_settings.switching.is_some()
            || self.device_lock(tool.setting()).is_some()
        {
            return;
        }
        self.device_settings.switching = Some(tool);
        self.share_device_switch(tool, on);
        self.everywhere.saving += 1;
        self.call(call, move |main, answer| {
            main.everywhere.saving -= 1;
            main.device_settings.switching = None;
            if let Err(refusal) = answer {
                // The server saves the switch before it prepares the tools.
                let held = main.device_switch(tool);
                let word = if on { "on" } else { "off" };
                let failed = if held == on {
                    format!("{subject} is {word}, but an error followed")
                } else {
                    format!("{subject} was not turned {word}")
                };
                main.say_refused(title_of(&refusal, failed, subject), why(&refusal));
            }
        });
    }

    /// Whether the switch is on here.
    pub(super) fn device_switch(&self, tool: Tool) -> bool {
        match tool {
            Tool::Hub => self.device_hub_on(),
            Tool::Agent => self.agent_device_access(),
        }
    }

    pub fn show_tool_versions(&mut self, tool: Tool) {
        let state = &mut self.device_settings;
        state.details = (state.details != Some(tool)).then_some(tool);
    }

    /// Looks which versions are installed.
    pub fn check_device_versions(&mut self) {
        if self.device_settings.working.is_some() {
            return;
        }
        self.device_settings.working = Some(Working::Check);
        self.call(hosts::inspect(), |main, answer| {
            main.device_settings.working = None;
            if let Err(refusal) = answer {
                main.say_refused("Versions were not checked", why(&refusal));
            }
        });
    }

    pub fn update_device_tool(&mut self, tool: Tool) {
        if !self.changes_devices() || self.device_settings.working.is_some() {
            return;
        }
        self.device_settings.working = Some(Working::Update(tool));
        self.device_settings.failed_update = None;
        self.call(hosts::update_tool(tool.wire()), move |main, answer| {
            main.device_settings.working = None;
            if let Err(refusal) = answer {
                let words = why(&refusal);
                main.device_settings.failed_update = Some((tool, words.clone()));
                let failed = format!("{} was not updated", tool.name());
                main.say_refused(title_of(&refusal, failed, tool.name()), words);
            }
        });
    }

    /// Tries a host that failed again.
    pub fn retry_saved_host(&mut self, id: &str, label: &str) {
        if !self.changes_devices() || !self.device_settings.retrying.insert(id.to_owned()) {
            return;
        }
        let (id, label) = (id.to_owned(), label.to_owned());
        self.call(
            talia_native_client::devices::retry(&id),
            move |main, answer| {
                main.device_settings.retrying.remove(&id);
                if let Err(refusal) = answer {
                    let failed = format!("{label} was not tried again");
                    main.say_refused(title_of(&refusal, failed, &label), why(&refusal));
                }
            },
        );
    }

    /// Looks for the devices of every host again.
    pub fn look_for_devices(&mut self) {
        if self.device_settings.looking {
            return;
        }
        self.device_settings.looking = true;
        self.call(hosts::refresh(), |main, answer| {
            main.device_settings.looking = false;
            if let Err(refusal) = answer {
                let failed = "Devices were not looked for".to_owned();
                main.say_refused(title_of(&refusal, failed, "Devices"), why(&refusal));
            }
        });
    }

    fn may_edit_hosts(&self) -> bool {
        self.changes_devices() && self.device_lock(hosts::HOSTS).is_none()
    }

    /// Opens the dialog for a new host, or for the one with this id.
    pub fn edit_device_host(&mut self, id: Option<&str>) {
        if !self.may_edit_hosts() || self.cloud_editor().is_some() {
            return;
        }
        let row = id.and_then(|key| self.listed_device_host(key));
        if id.is_some() && row.is_none() {
            return;
        }
        let (edited, only) = match row {
            Some(row) => (Some(row.host), row.only),
            None => (None, None),
        };
        let id = match &edited {
            Some(host) => host.id.clone(),
            None => hosts::host_id(&self.new_id("host")).to_owned(),
        };
        let field = |words: &str| {
            let mut edit = TextEdit::default();
            edit.replace_text(words);
            edit
        };
        let of = edited.as_ref();
        let port = of.and_then(|host| host.port).map(|port| port.to_string());
        let identity = of.and_then(|host| host.identity_file.clone());
        self.device_settings.opened += 1;
        self.device_settings.editor = Some(Editor {
            number: self.device_settings.opened,
            name: field(of.map_or("", |host| &host.label)),
            target: field(of.map_or("", |host| &host.target)),
            identity: field(identity.as_deref().unwrap_or_default()),
            port: field(port.as_deref().unwrap_or_default()),
            options: port.is_some() || identity.is_some(),
            edited,
            id,
            only,
            test: None,
            saving: false,
        });
    }

    #[must_use]
    pub fn device_editor(&self) -> Option<&Editor> {
        self.device_settings.editor.as_ref()
    }

    pub fn device_editor_mut(&mut self) -> Option<&mut Editor> {
        self.device_settings.editor.as_mut()
    }

    pub fn close_device_editor(&mut self) {
        if self.device_editor().is_some_and(|editor| !editor.saving) {
            self.device_settings.editor = None;
        }
    }

    pub fn show_ssh_options(&mut self) {
        if let Some(editor) = self.device_editor_mut() {
            editor.options = !editor.options;
        }
    }

    /// Whether another client or an agent took the edited host away: saving would add it again.
    #[must_use]
    pub fn device_editor_gone(&self) -> bool {
        self.device_editor().is_some_and(|editor| {
            let edited = editor.edited.as_ref();
            edited.is_some_and(|host| self.device_host_gone(host, editor.only.as_ref()))
        })
    }

    /// Whether what the form says can be saved now.
    #[must_use]
    pub fn can_save_device_host(&self) -> bool {
        self.may_edit_hosts()
            && !self.device_settings.writing
            && !self.device_editor_gone()
            && self.device_editor().is_some_and(|editor| {
                !editor.name.text.trim().is_empty() && editor.host().is_some()
            })
            && !self.device_form_pending()
    }

    /// Has every server the page is about try the connection that the form says.
    pub fn check_device_form(&mut self) {
        if !self.changes_devices() || self.device_form_pending() {
            return;
        }
        let Some(editor) = self.device_editor() else {
            return;
        };
        let Some(host) = editor.host() else { return };
        let asked = By::Dialog(editor.number, editor.destination());
        let test = self.test_device_host(host, asked);
        if let Some(editor) = self.device_editor_mut() {
            editor.test = Some(test);
        }
    }

    /// Checks the connection of a host that is saved, from every server the page is about.
    pub fn check_device_host(&mut self, id: &str) {
        if !self.changes_devices() || self.testing_device_host(id) {
            return;
        }
        if let Some(row) = self.listed_device_host(id) {
            self.test_device_host(row.host, By::Row(row.key));
        }
    }

    /// Saves what the form says.
    pub fn save_device_host(&mut self) {
        if !self.can_save_device_host() {
            return;
        }
        let Some(editor) = self.device_editor() else {
            return;
        };
        let Some(host) = editor.host() else { return };
        let (number, edited) = (editor.number, editor.edited.clone());
        // A server that came back since may have another host under its id.
        let only = editor.only.clone().or_else(|| {
            let edited = edited.as_ref()?;
            let mut rows = self.listed_device_hosts().into_iter();
            rows.find(|row| row.host == *edited)?.only
        });
        self.write_device_host(&host, false, edited.as_ref(), only.as_ref(), Some(number));
    }

    /// Asks whether this host is to be removed.
    pub fn ask_remove_device_host(&mut self, id: &str) {
        if self.may_edit_hosts() && !self.device_settings.writing {
            self.device_settings.removing = Some(id.to_owned());
        }
    }

    /// The host whose removal is asked about, while it is still there.
    #[must_use]
    pub fn removing_device_host(&self) -> Option<Listed> {
        let id = self.device_settings.removing.as_deref()?;
        self.listed_device_host(id)
    }

    pub fn keep_device_host(&mut self) {
        self.device_settings.removing = None;
    }

    /// Removes the host that was asked about.
    pub fn remove_device_host(&mut self) {
        let found = self.removing_device_host();
        self.device_settings.removing = None;
        if !self.may_edit_hosts() || self.device_settings.writing {
            return;
        }
        if let Some(row) = found {
            self.write_device_host(&row.host, true, None, row.only.as_ref(), None);
        }
    }
}
