//! Folders of device state (`DeviceDirectory.ts`): only below
//! `<state>/device`, each step readable by the user alone, because the daemon
//! checks every ancestor.

use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Component, Path};

pub fn ensure(state_dir: &Path, directory: &Path) -> io::Result<()> {
    let relative = directory
        .strip_prefix(state_dir)
        .ok()
        .filter(|relative| {
            let mut parts = relative.components();
            parts.next() == Some(Component::Normal("device".as_ref()))
                && parts.all(|part| matches!(part, Component::Normal(_)))
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid device state path"))?;
    let mut current = state_dir.to_path_buf();
    for part in relative.components() {
        current.push(part);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&current)?;
        let info = std::fs::symlink_metadata(&current)?;
        if !info.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a device state directory",
            ));
        }
        if info.permissions().mode() & 0o777 != 0o700 {
            std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}
