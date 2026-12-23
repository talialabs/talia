//! The desktop portal (`xdg-desktop-portal`): its screenshot, its chooser, and the global
//! shortcut.
//!
//! Stubs: the builder of the portal fills them in.

use rune_dbus::Connection;

use super::{Env, keys::Chord, shortcut};
use crate::snapshot::{Ask, Failure, Taken};

/// Tells the portal who calls (`org.freedesktop.host.portal.Registry`); one that has no registry
/// is not an error.
pub fn register(_bus: &Connection) -> Result<(), Failure> {
    Ok(())
}

/// Whether the screenshot portal can take the active window without asking which.
pub fn takes_the_active_window(_bus: &Connection) -> Result<bool, Failure> {
    Ok(false)
}

pub fn take(_env: &Env, _ask: &Ask) -> Result<Taken, Failure> {
    Err(Failure::NoWindow)
}

/// The desktop asks the person what to capture.
pub fn pick(_env: &Env, _ask: &Ask) -> Result<Taken, Failure> {
    Err(Failure::NoWindow)
}

/// The portal's global shortcut (`PortalCaptureShortcut.ts`). `hyprland`: the binding is the
/// person's own config, which names [`super::HYPRLAND_CAPTURE_ACTION`].
pub fn shortcut(
    _env: &Env,
    _chord: &Chord,
    _hyprland: bool,
    _events: shortcut::Events,
) -> shortcut::Listener {
    shortcut::Listener::default()
}
