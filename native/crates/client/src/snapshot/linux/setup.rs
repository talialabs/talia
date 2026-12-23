//! How SnapShots stand on this Linux desktop, as the page is told (`DesktopSnapShotState`), and
//! what the page says and offers of it (`SnapShotSettings.logic.ts`,
//! `SnapShotSetupDialog.logic.ts`). Where the web app names a helper of its own for Hyprland,
//! talia says `grim`, the program it takes the picture with.

use std::path::PathBuf;

use super::{Backend, Compositor};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// Wayland.
    Portal,
    #[default]
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionStatus {
    NotInstalled,
    Disabled,
    Enabled,
    RestartRequired,
    UpdateRequired,
    ExtensionsDisabled,
    Unsupported,
    Error,
}

/// The GNOME Shell extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extension {
    pub status: ExtensionStatus,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperStatus {
    NotInstalled,
    UpdateRequired,
    Ready,
    Error,
}

/// What a desktop needs before talia may take pictures on it: KDE's leave, or `grim` for
/// Hyprland.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Helper {
    pub status: HelperStatus,
    pub message: String,
}

/// How the global shortcut stands, where talia or the desktop holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shortcut {
    pub registered: bool,
    pub pending: bool,
    pub can_retry: Option<bool>,
    /// The desktop's own words for the keys.
    pub label: Option<String>,
    pub message: Option<String>,
    /// Niri and Hyprland: the app listens; the keys are the config's.
    pub action_registered: Option<bool>,
    /// A press of it has arrived.
    pub verified: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub mode: Mode,
    pub desktop: Option<Compositor>,
    pub backend: Option<Backend>,
    pub gnome: Option<Extension>,
    pub kde: Option<Helper>,
    pub hyprland: Option<Helper>,
    pub shortcut: Shortcut,
    /// The line for Niri's or Hyprland's config, and the file it goes into.
    pub shortcut_binding: Option<String>,
    pub shortcut_config_path: Option<PathBuf>,
    /// What keeps capture from working at all.
    pub message: Option<String>,
}

/// The kind of set-up (`captureSetupBackend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Direct,
    Niri,
    Kde,
    Hyprland,
    Portal,
    Gnome,
    Picker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Access,
    Shortcut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Error,
}

/// The Advanced row that says what this desktop captures with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperRow {
    pub tone: Tone,
    pub label: &'static str,
    pub description: String,
    pub needs_setup: bool,
}

impl State {
    #[must_use]
    pub fn kind(&self) -> Kind {
        if self.mode != Mode::Portal {
            return Kind::Direct;
        }
        match self.backend {
            Some(Backend::Niri) => Kind::Niri,
            Some(Backend::Kde) => Kind::Kde,
            Some(Backend::Hyprland) => Kind::Hyprland,
            Some(Backend::ScreenshotPortal) => Kind::Portal,
            Some(Backend::Picker)
                if self.gnome.as_ref().map(|gnome| gnome.status)
                    == Some(ExtensionStatus::Unsupported) =>
            {
                Kind::Picker
            }
            Some(Backend::GnomeExtension) => Kind::Gnome,
            _ if self.gnome.is_some() => Kind::Gnome,
            _ => Kind::Picker,
        }
    }

    /// `captureSetupDesktopName`.
    #[must_use]
    pub fn desktop_name(&self) -> Option<&'static str> {
        if self.mode != Mode::Portal {
            return None;
        }
        let named = self.desktop.or(match self.kind() {
            Kind::Gnome => Some(Compositor::Gnome),
            Kind::Kde => Some(Compositor::Kde),
            Kind::Niri => Some(Compositor::Niri),
            Kind::Hyprland => Some(Compositor::Hyprland),
            Kind::Direct | Kind::Portal | Kind::Picker => None,
        })?;
        Some(match named {
            Compositor::Gnome => "GNOME",
            Compositor::Kde => "KDE Plasma",
            Compositor::Niri => "Niri",
            Compositor::Hyprland => "Hyprland",
        })
    }

    fn gnome_status(&self) -> Option<ExtensionStatus> {
        self.gnome.as_ref().map(|gnome| gnome.status)
    }

    fn helper_status(&self) -> Option<HelperStatus> {
        let helper = match self.kind() {
            Kind::Hyprland => &self.hyprland,
            _ => &self.kde,
        };
        helper.as_ref().map(|helper| helper.status)
    }

    /// `captureSetupAccessReady`.
    #[must_use]
    pub fn access_ready(&self) -> bool {
        if self.mode == Mode::Unavailable || self.message.is_some() {
            return false;
        }
        match self.kind() {
            Kind::Gnome => {
                self.gnome_status() == Some(ExtensionStatus::Enabled)
                    && self.backend == Some(Backend::GnomeExtension)
            }
            Kind::Kde | Kind::Hyprland => self.helper_status() == Some(HelperStatus::Ready),
            Kind::Direct | Kind::Niri | Kind::Portal | Kind::Picker => true,
        }
    }

    /// What "Check again" found (`captureSetupCheckMessage`).
    #[must_use]
    pub fn check_message(&self) -> &'static str {
        let kind = self.kind();
        let failed = match kind {
            Kind::Gnome => self.gnome_status() == Some(ExtensionStatus::Error),
            Kind::Kde | Kind::Hyprland => self.helper_status() == Some(HelperStatus::Error),
            _ => false,
        };
        if self.message.is_some() || failed {
            "Still unable to check access. See Advanced for help."
        } else if kind == Kind::Picker {
            "Ready. You'll choose a window each time."
        } else if kind == Kind::Gnome
            && self.gnome_status() == Some(ExtensionStatus::RestartRequired)
        {
            "Still waiting for you to sign out and back in."
        } else if self.access_ready() {
            "Ready. Continue to choose your shortcut."
        } else {
            "Not ready yet. Finish the step above."
        }
    }

    /// `captureSetupShortcutReady`; `unsaved`: keys are chosen and not saved yet.
    #[must_use]
    pub fn shortcut_ready(&self, unsaved: bool) -> bool {
        if unsaved || !self.access_ready() {
            return false;
        }
        match self.backend {
            Some(Backend::Hyprland) => self.shortcut.action_registered == Some(true),
            Some(Backend::Niri) => self.shortcut_binding.is_some(),
            _ => self.shortcut.registered || self.shortcut.pending,
        }
    }

    /// `captureSetupInitialStep`; no step asked for resumes where the set-up stands.
    #[must_use]
    pub fn initial_step(&self, requested: Option<Step>) -> Step {
        if !self.access_ready() {
            return Step::Access;
        }
        requested.unwrap_or_else(|| {
            if (self.mode != Mode::Portal && !self.shortcut.registered)
                || self.kind() == Kind::Picker
            {
                Step::Access
            } else {
                Step::Shortcut
            }
        })
    }

    /// The line under the switch (`snapShotStatus`).
    #[must_use]
    pub fn status(&self, enabled: bool) -> String {
        if self.mode == Mode::Unavailable {
            return self
                .message
                .clone()
                .unwrap_or_else(|| "Not supported on this platform.".to_owned());
        }
        if !enabled {
            return "Turn this on to set up snapshots.".to_owned();
        }
        self.summary().to_owned()
    }

    fn summary(&self) -> &'static str {
        if self.message.is_some() {
            return "Capture needs attention";
        }
        let hyprland = self.backend == Some(Backend::Hyprland);
        if hyprland && self.hyprland.as_ref().map(|h| h.status) != Some(HelperStatus::Ready) {
            return if self.hyprland.as_ref().map(|h| h.status) == Some(HelperStatus::Error) {
                "Check capture access in setup"
            } else {
                "Install grim to continue"
            };
        }
        let kind = self.kind();
        if kind == Kind::Gnome && self.gnome_status() != Some(ExtensionStatus::Enabled) {
            return "Set up active-window snapshots";
        }
        let kde = self.kde.as_ref().map(|helper| helper.status);
        if kind == Kind::Kde && kde != Some(HelperStatus::Ready) {
            return if kde == Some(HelperStatus::Error) {
                "Check capture access in setup"
            } else {
                "Install the capture helper to continue"
            };
        }
        if kind == Kind::Picker {
            return "Manual capture only. You'll choose a window each time";
        }
        if self.shortcut.pending {
            return if hyprland {
                "Connecting your shortcut…"
            } else {
                "Waiting for shortcut permission"
            };
        }
        if self.shortcut.verified {
            return "Ready to capture";
        }
        if (self.backend == Some(Backend::Niri) && self.shortcut_binding.is_some())
            || (hyprland && self.shortcut.action_registered == Some(true))
        {
            return "Use your shortcut from another app";
        }
        if self.shortcut.registered {
            return if self.shortcut.label.is_some() {
                "Ready to capture"
            } else {
                "Shortcut saved"
            };
        }
        "Finish shortcut setup"
    }

    /// The line at the shortcut (`snapShotShortcutStatus`).
    #[must_use]
    pub fn shortcut_status(&self) -> Option<String> {
        if self.backend == Some(Backend::Hyprland) {
            return self.shortcut.message.clone();
        }
        if self.shortcut.pending {
            return Some("Approve the shortcut permission prompt to continue.".to_owned());
        }
        if self.shortcut.registered {
            return (self.mode != Mode::Portal).then(|| "Shortcut saved.".to_owned());
        }
        self.shortcut.message.clone()
    }

    /// `snapShotSetupButtonLabel`.
    #[must_use]
    pub fn setup_button(&self) -> String {
        if self.access_ready() {
            return "Manage capture".to_owned();
        }
        self.desktop_name().map_or_else(
            || "Continue setup".to_owned(),
            |name| format!("Set up {name} capture"),
        )
    }

    /// Why there is no flash on this desktop (`snapShotFeedbackUnavailableMessage`): talia draws
    /// none over another app's window on Linux.
    #[must_use]
    pub fn feedback_unavailable(&self) -> Option<&'static str> {
        if self.mode != Mode::Portal {
            return None;
        }
        Some(match self.backend {
            Some(Backend::Niri) => "Capture effects aren't available on Niri.",
            _ => "Capture effects aren't available on this desktop.",
        })
    }

    /// What the switch says it does (`snapShotDescription`).
    #[must_use]
    pub fn description(&self) -> &'static str {
        if self.mode == Mode::Portal && self.kind() == Kind::Picker {
            "Automatic capture isn't available here. Choose a window instead."
        } else {
            "Capture a window and attach it to your current draft."
        }
    }

    /// `snapShotCaptureHelperStatus`.
    #[must_use]
    pub fn helper_row(&self) -> Option<HelperRow> {
        if self.mode == Mode::Unavailable {
            return None;
        }
        let row = |tone, label, description: &str, needs_setup| {
            Some(HelperRow {
                tone,
                label,
                description: description.to_owned(),
                needs_setup,
            })
        };
        if matches!(self.backend, Some(Backend::Kde | Backend::Hyprland)) {
            let hyprland = self.backend == Some(Backend::Hyprland);
            let helper = if hyprland {
                &self.hyprland
            } else {
                &self.kde
            };
            let desktop = if hyprland { "Hyprland" } else { "KDE" };
            let message = helper.as_ref().map(|helper| helper.message.as_str());
            return match helper.as_ref().map(|helper| helper.status) {
                Some(HelperStatus::Ready) => row(
                    Tone::Success,
                    "Ready",
                    &format!("Captures windows on {desktop}."),
                    false,
                ),
                Some(HelperStatus::UpdateRequired) => row(
                    Tone::Warning,
                    "Update available",
                    message.unwrap_or_default(),
                    true,
                ),
                Some(HelperStatus::Error) => {
                    row(Tone::Error, "Error", message.unwrap_or_default(), true)
                }
                _ => row(
                    Tone::Warning,
                    "Not installed",
                    &message.map_or_else(
                        || format!("Install the helper to capture windows on {desktop}."),
                        str::to_owned,
                    ),
                    true,
                ),
            };
        }
        if self.backend == Some(Backend::GnomeExtension) {
            let status = self.gnome_status();
            if status == Some(ExtensionStatus::Enabled) {
                return row(
                    Tone::Success,
                    "Ready",
                    "Captures windows with the GNOME extension.",
                    false,
                );
            }
            let tone = if status == Some(ExtensionStatus::Error) {
                Tone::Error
            } else {
                Tone::Warning
            };
            return row(
                tone,
                "Setup needed",
                "Set up the GNOME extension to capture windows.",
                true,
            );
        }
        row(
            Tone::Success,
            "Ready",
            "Included with talia. No download needed.",
            false,
        )
    }
}

/// Whether closing the set-up turns SnapShots off again (`captureSetupShouldDisableOnClose`).
#[must_use]
pub fn disable_on_close(was_enabled: bool, completed: bool) -> bool {
    !was_enabled && !completed
}
