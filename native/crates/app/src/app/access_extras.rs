//! Sharing & access: the machine's icon and the preview tunnel. Both are settings of the server.

use serde_json::{Value, json};
use talia_native_client::Call;
use talia_native_client::commits::refusal_words;
use talia_native_client::settings::{self, Machine};

use super::Main;
use super::notices::Notice;

#[derive(Default)]
pub struct State {
    /// A change of the tunnel that is on its way.
    pending: Option<bool>,
    /// The last change was not confirmed: what the tunnel is now is not known.
    unsure: bool,
    /// The connection was away since the server last said how it stands.
    stale: bool,
}

impl Main {
    /// Whether the server has a tunnel at all.
    pub(crate) fn tunnel_offered(&self) -> bool {
        self.server_config().value()["environment"]["capabilities"]["previewTunnelSetting"] == true
    }

    pub(crate) fn tunnel_pending(&self) -> Option<bool> {
        self.access_extras.pending
    }

    pub(crate) fn tunnel_unsure(&self) -> bool {
        self.access_extras.unsure
    }

    /// The connection was away, and the server has not said its settings since.
    pub(crate) fn tunnel_stale(&self) -> bool {
        self.access_extras.stale
    }

    /// Whether other devices may reach local servers, as far as this app can say. It says closed
    /// only when the server has said so, over a connection that has held since, and no change is
    /// open. A server that says nothing has it open, as the contract's default.
    pub fn tunnel_open(&self) -> bool {
        let said = self.server_config().settings()["enablePreviewTunnel"] != false;
        let doubt = self.access_extras.unsure || self.access_extras.stale;
        said || self.access_extras.pending == Some(true) || doubt
    }

    /// The connection is away: what was last heard may no longer hold.
    pub(super) fn access_extras_lost(&mut self) {
        self.access_extras.stale = true;
    }

    /// Opens or closes the tunnel.
    pub fn set_tunnel(&mut self, open: bool) {
        if self.access_extras.pending.is_some() {
            return;
        }
        self.clear_settings_problem();
        self.access_extras.pending = Some(open);
        let payload = settings::patch("enablePreviewTunnel", json!(open));
        self.call(Call::change(settings::UPDATE, payload), |main, answer| {
            main.access_extras.pending = None;
            match answer {
                Ok(settings) => {
                    main.access_extras.unsure = false;
                    main.settings_saved(settings);
                }
                Err(refusal) => {
                    main.access_extras.unsure = true;
                    main.settings_failed(format!(
                        "The preview tunnel may be open: {}",
                        refusal.text
                    ));
                }
            }
        });
    }

    /// The server has said how its settings stand, so nothing is in doubt.
    pub(super) fn access_extras_heard(&mut self) {
        self.access_extras.unsure = false;
        self.access_extras.stale = false;
    }

    /// Chooses the icon of the machine: nothing is kept for the one the server found.
    pub(crate) fn choose_machine_icon(&mut self, wire: &str) {
        if let Some(patch) = self.icon_patch(wire) {
            self.change_settings(patch);
        }
    }

    /// The same from its row, where no page says that it was refused.
    pub(super) fn choose_machine_icon_or_tell(&mut self, wire: &str) {
        let Some(patch) = self.icon_patch(wire) else {
            return;
        };
        self.call(
            Call::change(settings::UPDATE, patch),
            |main, answer| match answer {
                Ok(settings) => main.settings_saved(settings),
                Err(refusal) => {
                    let why = refusal_words(&refusal);
                    main.notify(Notice::error("Could not change the icon").text(why));
                }
            },
        );
    }

    fn icon_patch(&self, wire: &str) -> Option<Value> {
        let kind = { Machine::ALL.into_iter() }.find(|one| one.wire() == wire)?;
        let value = match self.detected_machine() == Some(kind) {
            true => Value::Null,
            false => Value::from(kind.wire()),
        };
        Some(settings::patch("environmentIcon", value))
    }

    /// What the server found its machine to be.
    pub(crate) fn detected_machine(&self) -> Option<Machine> {
        let found = &self.server_config().value()["environment"]["platform"]["machine"];
        Machine::ALL.into_iter().find(|one| found == one.wire())
    }
}
