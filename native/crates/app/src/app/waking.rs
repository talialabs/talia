//! What tells every connection, of the servers that are not shown too, to try at once or to ask
//! whether it still is one (upstream's `connection/platform.ts`).

use rune::{NetworkStatus, Tx};
use talia_native_client::{Action, Wake};

use super::{App, Screen};

impl App {
    pub fn woke(&mut self, wake: Wake) {
        if wake == Wake::Slept {
            self.forget_internet();
        }
        if let Screen::Main(main) = &mut self.screen {
            main.act(Action::Wake(wake));
        }
        for main in self.machines.every_parked() {
            main.act(Action::Wake(wake));
        }
        self.ssh_woke(wake);
        self.look_at_connect_again();
    }

    /// The window came to be seen, or is seen no longer.
    pub fn window_seen(&mut self, visible: bool, tx: &mut Tx) {
        self.unseen = !visible;
        self.hold_pictures(tx);
        if visible {
            self.window_is_back();
            self.woke(Wake::Seen);
            self.look_if_due(0, tx);
        }
        self.follow_ahead(self.time(), tx);
    }

    /// The system says something of the network.
    pub fn network_changed(&mut self, status: NetworkStatus) {
        let old = self.network.replace(status);
        // As upstream's, which counts the kind of the network and not the estimates of its speed.
        // The same words again are another network of the same kind.
        let estimates = old.is_some_and(|old| {
            old != status && (old.online, old.kind) == (status.online, status.kind)
        });
        if !estimates {
            self.on_new_network();
            self.woke(Wake::Network);
            self.limits_on_new_network(status.online);
        }
    }
}
