//! Niri (`NiriSnapShot.ts`, `NiriCaptureShortcut.ts`).

use super::{Env, shortcut};
use crate::snapshot::{Ask, Failure, Taken};

pub fn check(_env: &Env) -> Result<(), String> {
    Ok(())
}

pub fn take(_env: &Env, _ask: &Ask) -> Result<Taken, Failure> {
    Err(Failure::NoWindow)
}

pub(super) fn listen(_env: &Env, _events: shortcut::Events) -> shortcut::Listener {
    shortcut::Listener::default()
}
