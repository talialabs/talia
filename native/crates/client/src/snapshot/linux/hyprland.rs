//! Hyprland.

use super::{Env, setup};
use crate::snapshot::{Ask, Failure, Taken};

#[must_use]
pub fn state(_env: &Env) -> setup::Helper {
    setup::Helper {
        status: setup::HelperStatus::Error,
        message: String::new(),
    }
}

pub fn take(_env: &Env, _ask: &Ask) -> Result<Taken, Failure> {
    Err(Failure::NoWindow)
}
