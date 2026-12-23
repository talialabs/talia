//! KDE Plasma (`KdeSnapShot.ts`).
//!
//! Stubs: the builder of KDE fills them in.

use rune_dbus::Connection;

use super::{Env, setup};
use crate::snapshot::{Ask, Failure, Taken};

/// The version of KWin's screenshot interface; none when KWin has none.
pub fn version(_bus: &Connection) -> Result<Option<u32>, Failure> {
    Ok(None)
}

/// Whether KDE lets talia capture.
#[must_use]
pub fn state(_env: &Env) -> setup::Helper {
    setup::Helper {
        status: setup::HelperStatus::Error,
        message: "KDE capture is not built yet.".to_owned(),
    }
}

pub fn take(_env: &Env, _ask: &Ask) -> Result<Taken, Failure> {
    Err(Failure::NoWindow)
}
