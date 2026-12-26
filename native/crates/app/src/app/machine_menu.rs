//! The "…" of a machine's row in the settings, and what this app may do at that machine. Both read
//! what the session may do there, which a page about the machine reads only while it is open.

use std::collections::HashSet;

use rune::Tx;
use talia_native_client::connection::State as Connection;
use talia_native_client::network;

use super::notices::Notice;
use super::{App, Main};

#[derive(Default)]
pub struct State {
    /// The machine whose menu is open.
    menu: Option<String>,
    /// Its list of signs is shown.
    signs: bool,
    /// The machines whose permissions are listed.
    permissions: HashSet<String>,
}

impl State {
    pub(crate) fn menu(&self) -> Option<&str> {
        self.menu.as_deref()
    }

    pub(crate) fn shows_signs(&self) -> bool {
        self.signs
    }

    pub(crate) fn lists_permissions(&self, id: &str) -> bool {
        self.permissions.contains(id)
    }

    pub(super) fn forget(&mut self, id: &str) {
        self.permissions.remove(id);
        self.menu.take_if(|of| of == id);
    }
}

impl Main {
    /// Reads anew what the session may do, where a row said it: another connection may have
    /// another session.
    pub(super) fn row_session_reconnected(&mut self) {
        if self.session_scopes().is_some() || self.session_unverified().is_some() {
            self.ask_session();
        }
    }
}

impl App {
    fn read_session_of(&mut self, id: &str) {
        let screen = self.screen_of_mut(id);
        if let Some(main) = screen
            && matches!(main.view.connection, Connection::Connected { .. })
        {
            main.ask_session();
        }
    }

    pub(crate) fn toggle_machine_menu(&mut self, id: &str) {
        if self.machines.row.menu.take().as_deref() == Some(id) {
            return;
        }
        self.machines.row.menu = Some(id.to_owned());
        self.machines.row.signs = false;
        self.read_session_of(id);
    }

    pub(crate) fn close_machine_menu(&mut self) {
        self.machines.row.menu = None;
        self.machines.row.signs = false;
    }

    pub(crate) fn show_machine_signs(&mut self, shown: bool) {
        self.machines.row.signs = shown;
    }

    pub(crate) fn toggle_machine_permissions(&mut self, id: &str) {
        if self.machines.row.permissions.remove(id) {
            return;
        }
        self.machines.row.permissions.insert(id.to_owned());
        self.read_session_of(id);
    }

    /// Where an agent reaches this machine: nothing where it could not sign in there.
    pub(crate) fn machine_mcp_url(&self, id: &str) -> Option<String> {
        let screen = self.screen_of(id).and_then(Main::mcp_url);
        screen.map(|(url, _)| url).or_else(|| {
            let mut known = self.machines.known.iter();
            network::mcp_url(&known.find(|one| one.environment_id == id)?.origin)
        })
    }

    pub(crate) fn copy_machine_mcp_url(&mut self, id: &str, tx: &mut Tx) {
        self.close_machine_menu();
        let Some(url) = self.machine_mcp_url(id) else {
            return;
        };
        let how = format!("Add it to an agent, e.g. claude mcp add --transport http talia {url}");
        tx.copy(url);
        if let Some(main) = self.main_mut() {
            main.notify(Notice::success("MCP URL copied").text(how));
        }
    }

    /// The sign that this machine has in every app.
    pub(crate) fn choose_sign_of(&mut self, id: &str, wire: &str) {
        self.close_machine_menu();
        if let Some(main) = self.screen_of_mut(id) {
            main.choose_machine_icon_or_tell(wire);
        }
    }
}
