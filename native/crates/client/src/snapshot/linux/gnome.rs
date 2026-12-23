//! GNOME, with a Shell extension (`GnomeCaptureSetup.ts`).
//!
//! Stubs: the builder of GNOME fills them in.

use rune_dbus::Connection;

use super::{Env, setup};
use crate::snapshot::{Ask, Failure, Taken};

/// The version of the running extension; none when it does not run.
pub fn version(_bus: &Connection) -> Result<Option<u32>, Failure> {
    Ok(None)
}

#[must_use]
pub fn state(_env: &Env) -> setup::Extension {
    setup::Extension {
        status: setup::ExtensionStatus::Unsupported,
        message: "The GNOME extension is not built yet.".to_owned(),
    }
}

pub fn take(_env: &Env, _ask: &Ask) -> Result<Taken, Failure> {
    Err(Failure::NoWindow)
}
