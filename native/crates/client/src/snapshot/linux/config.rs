//! The person's compositor config (`CaptureShortcutConfig.ts`).

use std::path::PathBuf;

use super::{APP_ID, Env, keys};

/// The file Niri reads.
#[must_use]
pub fn niri_path(env: &Env) -> PathBuf {
    env.niri_config
        .clone()
        .unwrap_or_else(|| env.config_home().join("niri/config.kdl"))
}

/// The binding for Hyprland, and the file of the person's own that it goes into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HyprlandShortcut {
    pub binding: String,
    pub path: PathBuf,
}

/// `hyprlandCaptureShortcut`: the person's bindings file when there is one.
#[must_use]
pub fn hyprland_shortcut(env: &Env) -> HyprlandShortcut {
    let folder = env.config_home().join("hypr");
    let there = |name: &str| folder.join(name).exists();
    let lua = there("hyprland.lua");
    let bindings = if lua { "bindings.lua" } else { "bindings.conf" };
    let config = if there(bindings) {
        bindings
    } else if lua {
        "hyprland.lua"
    } else {
        "hyprland.conf"
    };
    let format = if lua {
        keys::Format::HyprlandLua
    } else {
        keys::Format::Hyprland
    };
    HyprlandShortcut {
        // The id is talia's own and the keys are the default ones: it cannot be refused.
        binding: keys::binding(format, APP_ID, keys::DEFAULT_KEYS).unwrap_or_default(),
        path: folder.join(config),
    }
}
