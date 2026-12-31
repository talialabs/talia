//! Whether Tailscale came back on this computer. The system does not say so where the way to the
//! internet stays the same: on Linux what tells of the network goes by the default route alone, which
//! Tailscale has no part in unless all goes through it. So its numbers are read from time to time
//! while a farther way is in use. That sends nothing.

use std::net::IpAddr;

use super::*;
use crate::transport;

/// While somebody uses the app. Hidden it is done with the look of each minute. Where there is no
/// connection it is done every ten seconds either way, with the clocks (`LOOK_EVERY`).
pub(super) const READ_EVERY: Duration = Duration::from_secs(10);

pub(in crate::client) struct Tailscale {
    /// Those that this computer has now. A test sets them.
    pub(in crate::client) numbers: Box<dyn Fn() -> Vec<IpAddr> + Send>,
    /// Those that it had when they were last read. None: they were not read yet.
    had: Option<Vec<IpAddr>>,
}

fn numbers_here() -> Vec<IpAddr> {
    #[cfg(feature = "testing")]
    if let Some(numbers) = &*made_up() {
        return numbers.clone();
    }
    transport::tailscales_numbers()
}

#[cfg(feature = "testing")]
fn made_up() -> std::sync::MutexGuard<'static, Option<Vec<IpAddr>>> {
    static MADE_UP: std::sync::Mutex<Option<Vec<IpAddr>>> = std::sync::Mutex::new(None);
    MADE_UP
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// For a test of the app: every client of this program takes these for the numbers that Tailscale
/// gave this computer.
#[cfg(feature = "testing")]
pub fn tailscale_has(numbers: &[IpAddr]) {
    *made_up() = Some(numbers.to_vec());
}

impl Default for Tailscale {
    fn default() -> Self {
        // What the computer has that runs the tests changes none of them.
        let numbers: Box<dyn Fn() -> Vec<IpAddr> + Send> = match cfg!(test) {
            true => Box::new(Vec::new),
            false => Box::new(numbers_here),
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
