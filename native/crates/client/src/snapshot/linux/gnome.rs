//! GNOME, with a Shell extension (`GnomeCaptureSetup.ts`, `LinuxSnapShot.ts`). GNOME gives no
//! program a picture of another's window, so talia brings an extension of its own, which answers
//! talia and nobody else.
//!
//! The extension's files are written into the person's home only when they press Install, into a
//! folder beside and then put in place.

use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rune_dbus::{Connection, Error, Value, VarDict};
use serde::Deserialize;

use super::act::fresh;
use super::setup::{Extension, ExtensionStatus};
use super::take::{CALL, connect};
use super::{CAPTURE_NAME, Env, fit};
use crate::snapshot::{Ask, Failure, Taken};

pub const UUID: &str = "snap-shot@talia.talialabs.dev";
const NAME: &str = "org.gnome.Shell.Extensions.TaliaSnapShot";
const PATH: &str = "/org/gnome/Shell/Extensions/TaliaSnapShot";
const SHELL: &str = "org.gnome.Shell";
const SHELL_PATH: &str = "/org/gnome/Shell";
const EXTENSIONS: &str = "org.gnome.Shell.Extensions";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// How long a picture may take.
const CAPTURE: Duration = Duration::from_secs(10);

/// The extension as it is built into the app.
const FILES: [(&str, &str); 3] = [
    (
        "metadata.json",
        include_str!("../../../assets/gnome-extension/metadata.json"),
    ),
    (
        "extension.js",
        include_str!("../../../assets/gnome-extension/extension.js"),
    ),
    (
        "captureService.js",
        include_str!("../../../assets/gnome-extension/captureService.js"),
    ),
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Metadata {
    uuid: String,
    version: u32,
    shell_version: Vec<String>,
}

fn metadata(text: &str) -> Result<Metadata, String> {
    let metadata: Metadata =
        serde_json::from_str(text).map_err(|error| format!("metadata.json: {error}"))?;
    if metadata.uuid != UUID {
        return Err("metadata.json is not of talia's extension.".to_owned());
    }
    Ok(metadata)
}

fn bundled() -> Result<Metadata, String> {
    metadata(FILES[0].1)
}

fn unavailable(error: &Error) -> bool {
    error
        .error_name()
        .is_some_and(rune_dbus::is_unavailable_error_name)
}

/// The version of the running extension; none when it does not run.
pub fn version(bus: &Connection) -> Result<Option<u32>, Failure> {
    let said = bus.call::<_, VarDict>(Some(NAME), PATH, Some(PROPERTIES), "GetAll", &(NAME,), CALL);
    match said {
        Ok(mut properties) => Ok(properties
            .remove("Version")
            .and_then(|value| u32::try_from(value).ok())),
        Err(error) if unavailable(&error) => Ok(None),
        Err(error) => Err(Failure::Failed(format!("the extension: {error}"))),
    }
}

/// The picture of the window in front, and what GNOME says of it.
pub fn take(env: &Env, ask: &Ask) -> Result<Taken, Failure> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Window {
        title: String,
        app_name: String,
        app_identifier: String,
    }
    let failed = |error: Error| Failure::Failed(format!("the extension: {error}"));
    let bus = connect(env)?;
    // The extension answers whoever holds this name, so no other program can use it. Another
    // talia that is capturing holds it: flag 4 does not queue behind it.
    if bus.request_name(CAPTURE_NAME, 4, CALL).map_err(failed)? != 1 {
        return Err(Failure::Failed(
            "another talia is capturing a window".to_owned(),
        ));
    }
    let (png, window): (Vec<u8>, String) = bus
        .call(
            Some(NAME),
            PATH,
            Some(NAME),
            "Capture",
            &(ask.flash,),
            CAPTURE,
        )
        .map_err(failed)?;
    let window: Window = serde_json::from_str(&window)
        .map_err(|error| Failure::Failed(format!("the extension's window: {error}")))?;
    Ok(Taken {
        png: fit(png)?,
        app_name: window.app_name,
        window_title: window.title,
        app_identifier: (!window.app_identifier.is_empty()).then_some(window.app_identifier),
    })
}

/// GNOME writes its numbers as doubles.
fn number(value: Value) -> Option<u32> {
    match value {
        Value::Variant(inner) => number(*inner),
        Value::F64(number) if number >= 0.0 && number <= f64::from(u32::MAX) => {
            // Checked: a whole number in range.
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let whole = number as u32;
            Some(whole)
        }
        Value::U32(number) => Some(number),
        Value::I32(number) => u32::try_from(number).ok(),
        _ => None,
    }
}

fn folder(env: &Env) -> PathBuf {
    env.data_home().join("gnome-shell/extensions").join(UUID)
}

fn installed(env: &Env) -> Result<Option<Metadata>, String> {
    match std::fs::read_to_string(folder(env).join("metadata.json")) {
        Ok(text) => metadata(&text).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("The installed extension cannot be read: {error}")),
    }
}

fn shell(env: &Env) -> Result<(Connection, VarDict, VarDict), String> {
    let bus = connect(env).map_err(|error| error.to_string())?;
    let silent = |error: Error| match error {
        Error::TimedOut => {
            "GNOME did not respond. Sign in to a GNOME Wayland session and try again.".to_owned()
        }
        error => error.to_string(),
    };
    let properties: VarDict = bus
        .call(
            Some(SHELL),
            SHELL_PATH,
            Some(PROPERTIES),
            "GetAll",
            &(EXTENSIONS,),
            CALL,
        )
        .map_err(silent)?;
    let info: VarDict = bus
        .call(
            Some(SHELL),
            SHELL_PATH,
            Some(EXTENSIONS),
            "GetExtensionInfo",
            &(UUID,),
            CALL,
        )
        .map_err(silent)?;
    Ok((bus, properties, info))
}

fn says(status: ExtensionStatus, message: impl Into<String>) -> Extension {
    Extension {
        status,
        message: message.into(),
    }
}

/// How the extension stands (`GnomeCaptureSetup.state`).
#[must_use]
pub fn state(env: &Env) -> Extension {
    look(env).unwrap_or_else(|why| says(ExtensionStatus::Error, why))
}

fn look(env: &Env) -> Result<Extension, String> {
    let (_, mut properties, mut info) = shell(env)?;
    let bundled = bundled()?;
    let installed = installed(env)?;
    let shell_version = properties
        .remove("ShellVersion")
        .and_then(|value| String::try_from(value).ok())
        .ok_or("GNOME returned no setup information.")?;
    let enabled_at_all = properties
        .remove("UserExtensionsEnabled")
        .and_then(|value| bool::try_from(value).ok())
        .ok_or("GNOME returned no setup information.")?;
    let state = info.remove("state").and_then(number);
    let loaded = info.remove("version").and_then(number);
    let why = info
        .remove("error")
        .and_then(|value| String::try_from(value).ok());
    let major = shell_version.split('.').next().unwrap_or_default();
    if !bundled.shell_version.iter().any(|one| one == major) {
        return Ok(says(
            ExtensionStatus::Unsupported,
            format!(
                "The bundled extension supports GNOME {}. This session runs GNOME {major}.",
                bundled.shell_version.join(", ")
            ),
        ));
    }
    let state = state.filter(|state| *state != 0);
    if state.is_none() && installed.is_none() {
        return Ok(says(
            ExtensionStatus::NotInstalled,
            "Install the bundled extension to capture the active window without a picker. No \
             download or administrator password is needed.",
        ));
    }
    if let Some(on_disk) = &installed
        && (state.is_none() || loaded.is_some_and(|loaded| loaded > 0 && on_disk.version > loaded))
    {
        return Ok(says(
            ExtensionStatus::RestartRequired,
            "Installed. Save your work, sign out of GNOME and sign back in, then return here to \
             enable the extension. Restarting talia alone is not enough.",
        ));
    }
    let have = installed.map(|one| one.version).or(loaded).unwrap_or(0);
    Ok(if have < bundled.version {
        says(
            ExtensionStatus::UpdateRequired,
            "A newer extension is bundled with this app. Install it, then sign out and back in to \
             load the update.",
        )
    } else if !enabled_at_all {
        says(
            ExtensionStatus::ExtensionsDisabled,
            "GNOME has disabled user extensions. Turn on Extensions in the GNOME Extensions app, \
             then check again. talia will not enable your other extensions for you.",
        )
    } else if state == Some(1) {
        says(
            ExtensionStatus::Enabled,
            "The talia extension is running. Active-window snapshots are available.",
        )
    } else if matches!(state, Some(3 | 4)) {
        says(
            ExtensionStatus::Error,
            why.filter(|why| !why.is_empty()).unwrap_or_else(|| {
                "GNOME could not load the extension. Check GNOME Extensions for details, or sign \
                 out and back in."
                    .to_owned()
            }),
        )
    } else {
        says(
            ExtensionStatus::Disabled,
            "Enable the talia extension to allow active-window snapshots. You can disable it here \
             at any time.",
        )
    })
}

/// Writes the extension, if the state asks for it.
pub(super) fn install(env: &Env) -> Result<(), String> {
    let stands = state(env);
    if !matches!(
        stands.status,
        ExtensionStatus::NotInstalled | ExtensionStatus::UpdateRequired
    ) {
        return Err(stands.message);
    }
    // GNOME finds a newly installed extension at the next sign-in.
    write(env).map_err(|why| why.to_string())
}

#[derive(Debug, thiserror::Error)]
enum NotWritten {
    #[error("The extension could not be installed: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Said(String),
}

fn write(env: &Env) -> Result<(), NotWritten> {
    let target = folder(env);
    let parent = env.data_home().join("gnome-shell/extensions");
    std::fs::create_dir_all(&parent)?;
    let existing = match std::fs::symlink_metadata(&target) {
        Ok(data) => Some(data),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if existing.as_ref().is_some_and(|data| !data.is_dir()) {
        return Err(NotWritten::Said(
            "The extension installation is not a regular directory. Manage it in GNOME \
             Extensions instead."
                .to_owned(),
        ));
    }
    if existing.is_some()
        && let Some(there) = installed(env).map_err(NotWritten::Said)?
        && there.version > bundled().map_err(NotWritten::Said)?.version
    {
        return Err(NotWritten::Said(
            "A newer extension is installed. Update talia instead of replacing it.".to_owned(),
        ));
    }
    let staged = fresh(&parent, ".talia-capture-install-")?;
    let done = place(env, &staged, &target, existing.is_some());
    if done.is_err() {
        std::fs::remove_dir_all(&staged).ok();
    }
    done
}

fn place(env: &Env, staged: &Path, target: &Path, replaces: bool) -> Result<(), NotWritten> {
    for (name, text) in FILES {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(staged.join(name))?;
        file.write_all(text.as_bytes())?;
        file.set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755))?;
    // What was there is kept, aside.
    let backup = if replaces {
        let backups = env.data_home().join("talia/extension-backups");
        std::fs::create_dir_all(&backups)?;
        let backup = fresh(&backups, "capture-")?.join(UUID);
        std::fs::rename(target, &backup)?;
        Some(backup)
    } else {
        None
    };
    if let Err(error) = std::fs::rename(staged, target) {
        if let Some(backup) = backup {
            std::fs::rename(backup, target)?;
        }
        return Err(error.into());
    }
    Ok(())
}

/// Turns the extension on or off (`EnableExtension`, `DisableExtension`). It is turned on only
/// from "installed and off".
pub(super) fn switch(env: &Env, on: bool) -> Result<(), String> {
    if on {
        let stands = state(env);
        if stands.status != ExtensionStatus::Disabled {
            return Err(stands.message);
        }
    }
    let bus = connect(env).map_err(|error| error.to_string())?;
    let done: bool = bus
        .call(
            Some(SHELL),
            SHELL_PATH,
            Some(EXTENSIONS),
            if on {
                "EnableExtension"
            } else {
                "DisableExtension"
            },
            &(UUID,),
            CALL,
        )
        .map_err(|error| error.to_string())?;
    if done {
        Ok(())
    } else {
        Err("GNOME has not loaded the extension. Sign out and back in, then try again.".to_owned())
    }
}
