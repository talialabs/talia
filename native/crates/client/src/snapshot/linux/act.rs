//! What the set-up of a desktop does when the person presses for it.

use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use super::{Env, gnome, kde};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    InstallExtension,
    EnableExtension,
    DisableExtension,
    InstallKdeHelper,
    RemoveKdeHelper,
}

/// Does `action`. It writes into the person's home or asks their desktop: not for the thread
/// that draws.
///
/// # Errors
/// With what the person is told.
pub fn perform(env: &Env, action: Action) -> Result<(), String> {
    let session = match action {
        Action::InstallExtension | Action::EnableExtension | Action::DisableExtension => env
            .is_gnome()
            .then_some(())
            .ok_or("Extension setup requires a GNOME Wayland session outside a sandbox."),
        Action::InstallKdeHelper | Action::RemoveKdeHelper => env
            .is_kde()
            .then_some(())
            .ok_or("Helper setup requires a KDE Plasma Wayland session outside a sandbox."),
    };
    session?;
    if !super::wayland(env) {
        return Err(
            "SnapShots require a Wayland session. X11 capture is not supported.".to_owned(),
        );
    }
    match action {
        Action::InstallExtension => gnome::install(env),
        Action::EnableExtension => gnome::switch(env, true),
        Action::DisableExtension => gnome::switch(env, false),
        Action::InstallKdeHelper => kde::install(env),
        Action::RemoveKdeHelper => kde::remove(env),
    }
}

/// A folder of a name nobody else has, made by us, for us alone.
pub(super) fn fresh(parent: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    let mut id = [0_u8; 8];
    getrandom::fill(&mut id).map_err(std::io::Error::other)?;
    let name: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
    let folder = parent.join(format!("{prefix}{name}"));
    std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
    Ok(folder)
}
