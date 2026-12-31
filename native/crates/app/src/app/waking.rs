//! What tells every connection, of the servers that are not shown too, to try at once or to ask
//! whether it still is one (upstream's `connection/platform.ts`).

use rune::NetworkStatus;
use talia_native_client::{Action, Wake};

use super::{App, Screen};

impl App {
    pub fn woke(&mut self, wake: Wake) {
        if let Screen::Main(main) = &mut self.screen {
            main.act(Action::Wake(wake));
        }
        for main in self.machines.every_parked() {
            main.act(Action::Wake(wake));
        }
        self.ssh_woke(wake);
        self.look_at_connect_again();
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
            self.forget_internet();
            // At once: a machine is not blamed for what is over, or has just begun.
            self.tend_internet();
            self.woke(Wake::Network);
            self.limits_on_new_network(status.online);
        }
    }
}
