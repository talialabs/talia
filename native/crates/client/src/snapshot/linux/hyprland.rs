//! Hyprland. The web app takes the window with a helper of its own that it installs; talia asks
//! `hyprctl` where the focused window is and has `grim` take that part of the screen, so there is
//! nothing to install but `grim`.
//!
//! What the compositor says of a window goes into the message and nowhere else: no log.

use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::{Env, picture, setup};
use crate::snapshot::{Ask, Failure, Taken, run};

const LIMIT: Duration = Duration::from_secs(5);
const UNTITLED: &str = "Active window";
const NEEDS_GRIM: &str = "Install grim to capture windows on Hyprland.";
const NEEDS_HYPRCTL: &str = "hyprctl is not installed. It comes with Hyprland.";

/// Whether the program is there to be run.
fn found(env: &Env, name: &str) -> bool {
    let runs = |path: &Path| {
        std::fs::metadata(path)
            .is_ok_and(|data| data.is_file() && data.permissions().mode() & 0o111 != 0)
    };
    if env.tools.is_some() {
        return runs(&env.program(name));
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|folder| runs(&folder.join(name))))
}

/// What a capture here needs.
#[must_use]
pub fn state(env: &Env) -> setup::Helper {
    let (status, message) = if !found(env, "hyprctl") {
        (setup::HelperStatus::Error, NEEDS_HYPRCTL)
    } else if !found(env, "grim") {
        (setup::HelperStatus::NotInstalled, NEEDS_GRIM)
    } else {
        (
            setup::HelperStatus::Ready,
            "grim is installed. Next, choose your shortcut.",
        )
    };
    setup::Helper {
        status,
        message: message.to_owned(),
    }
}

fn hyprctl(env: &Env, args: &[&str]) -> Result<String, Failure> {
    run(&env.program("hyprctl"), args, "", LIMIT).map_err(Failure::Failed)
}

/// The focused window, when it is one that can be seen.
#[derive(Debug, PartialEq)]
struct Window {
    address: String,
    pid: u64,
    title: String,
    class: String,
    at: (i64, i64),
    size: (i64, i64),
}

fn window(printed: &str) -> Option<Window> {
    let value: Value = serde_json::from_str(printed).ok()?;
    let pair = |key: &str| Some((value[key][0].as_i64()?, value[key][1].as_i64()?));
    let window = Window {
        address: value["address"].as_str()?.to_owned(),
        pid: value["pid"].as_u64()?,
        title: value["title"].as_str().unwrap_or_default().to_owned(),
        class: value["class"].as_str().unwrap_or_default().to_owned(),
        at: pair("at")?,
        size: pair("size")?,
    };
    let shown = value["mapped"].as_bool() != Some(false) && value["hidden"].as_bool() != Some(true);
    let sized = (1..=32_768).contains(&window.size.0) && (1..=32_768).contains(&window.size.1);
    (shown && sized && window.pid > 0).then_some(window)
}

fn active(env: &Env) -> Result<Option<Window>, Failure> {
    Ok(window(&hyprctl(env, &["-j", "activewindow"])?))
}

/// A folder of this user's alone, gone when the capture ends.
struct Private(PathBuf);

impl Private {
    fn new(within: &Path, id: &str) -> Result<Self, Failure> {
        let path = within.join(format!("talia-hyprland-{id}"));
        // One that is there already is not ours, and nothing in it is touched.
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|error| Failure::Failed(error.to_string()))?;
        Ok(Self(path))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        std::fs::remove_file(self.0.join("capture.png")).ok();
        std::fs::remove_dir(&self.0).ok();
    }
}

/// Takes the focused window.
///
/// # Errors
/// When nothing was taken.
pub fn take(env: &Env, ask: &Ask) -> Result<Taken, Failure> {
    if !found(env, "grim") {
        return Err(Failure::Setup(NEEDS_GRIM.to_owned()));
    }
    // A locked screen is not to be looked at; a Hyprland that cannot say is taken as open.
    let locked = hyprctl(env, &["-j", "locked"])
        .ok()
        .and_then(|printed| serde_json::from_str::<Value>(&printed).ok()?["locked"].as_bool());
    if locked == Some(true) {
        return Err(Failure::Refused);
    }
    let before = active(env)?.ok_or(Failure::NoWindow)?;
    let folder = Private::new(&ask.folder, &ask.id)?;
    let file = folder.0.join("capture.png");
    let path = file
        .to_str()
        .ok_or_else(|| Failure::Failed("a path that is not text".to_owned()))?;
    let region = format!(
        "{},{} {}x{}",
        before.at.0, before.at.1, before.size.0, before.size.1
    );
    run(&env.program("grim"), &["-g", &region, path], "", LIMIT).map_err(Failure::Failed)?;
    let png = picture::read(&file)?;
    // A window that changed meanwhile still gives the picture, but not its successor's words.
    let unchanged = active(env)
        .ok()
        .flatten()
        .is_some_and(|after| after == before);
    if let Some(process) = ask.not_process {
        // Back to talia, with the picture; a compositor that refuses leaves the person there.
        hyprctl(env, &["dispatch", "focuswindow", &format!("pid:{process}")]).ok();
    }
    let said = |value: &str| {
        let value = value.trim();
        (unchanged && !value.is_empty()).then(|| value.to_owned())
    };
    let class = said(&before.class);
    Ok(Taken {
        png,
        app_name: class.clone().unwrap_or_else(|| UNTITLED.to_owned()),
        window_title: said(&before.title).unwrap_or_else(|| UNTITLED.to_owned()),
        app_identifier: class,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_cannot_be_seen_is_not_taken() {
        let said = |extra: &str| {
            window(&format!(
                r#"{{"address":"0x1","pid":7,"title":"t","class":"c","at":[-10,5],"size":[20,30]{extra}}}"#
            ))
        };
        let seen = said("").expect("a window");
        assert_eq!((seen.at, seen.size), ((-10, 5), (20, 30)));
        assert_eq!(said(r#","hidden":true"#), None);
        assert_eq!(said(r#","mapped":false"#), None);
        assert_eq!(said(r#","size":[0,30]"#), None);
        assert_eq!(window("{}"), None);
        assert_eq!(window("Invalid"), None);
    }
}
