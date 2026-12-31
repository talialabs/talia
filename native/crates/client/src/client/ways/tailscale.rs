//! Whether Tailscale came back on this computer. The system does not say so where the way to the
//! internet stays the same: on Linux what tells of the network goes by the default route alone, which
//! Tailscale has no part in unless all goes through it. So its numbers are read from time to time
//! while a farther way is in use. That sends nothing.

use std::net::IpAddr;

use super::*;
use crate::transport;

/// While somebody uses the app. Hidden it is done with the look of each minute.
pub(super) const READ_EVERY: Duration = Duration::from_secs(10);

pub(in crate::client) struct Tailscale {
    /// Those that this computer has now. A test sets them.
    pub(in crate::client) numbers: Box<dyn Fn() -> Vec<IpAddr> + Send>,
    /// Those that it had when they were last read. None: they were not read yet.
    had: Option<Vec<IpAddr>>,
}

impl Default for Tailscale {
    fn default() -> Self {
        // What the computer has that runs the tests changes none of them.
        let numbers: Box<dyn Fn() -> Vec<IpAddr> + Send> = match cfg!(test) {
            true => Box::new(Vec::new),
            false => Box::new(transport::tailscales_numbers),
        };
        Self { numbers, had: None }
    }
}

impl Tailscale {
    /// Whether there is a number that was not there at the last call.
    pub(in crate::client) fn is_new(&mut self) -> bool {
        let now = (self.numbers)();
        let had = self.had.replace(now.clone());
        had.is_some_and(|had| now.iter().any(|number| !had.contains(number)))
    }
}
