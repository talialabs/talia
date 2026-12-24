//! The machine a project is added on: whichever server's screen the steps of "Add project" are of.

use talia_native_client::connection::State as Connection;

use super::{App, Main};

/// A machine as the steps name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub name: String,
    pub connected: bool,
}

impl App {
    /// The machine that "Add project" works on, once there is a second one it could be.
    #[must_use]
    pub fn adding_on(&self, main: &Main) -> Option<Machine> {
        self.several_servers().then(|| Machine {
            name: self.machine_name(self.shown_server(), main),
            connected: matches!(main.view.connection, Connection::Connected { .. }),
        })
    }
}
