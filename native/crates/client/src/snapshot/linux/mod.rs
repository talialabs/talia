//! SnapShots on Linux (`linuxCaptureSession.ts`, `LinuxSnapShot.ts`): which desktop this is, and
//! the way of taking a picture on each. Only Wayland: the web app does not capture on X11 either.
//!
//! - Niri and Hyprland: [`niri`], [`hyprland`]; their shortcut is a binding in their own config
//!   ([`config`], [`edit`]).
//! - The desktop portal, KDE and GNOME: [`portal`], [`kde`], [`gnome`].
//!
//! Where programs and the session bus are comes from [`Env`], so that a test gives its own.

pub mod config;
pub mod edit;
pub mod kdl;
pub mod keys;
mod picture;
pub mod setup;

/// A step of a desktop's set-up, which the person presses for ([`perform`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    InstallExtension,
    EnableExtension,
    DisableExtension,
    InstallKdeHelper,
    RemoveKdeHelper,
}

#[cfg(all(unix, not(target_os = "macos")))]
mod act;
#[cfg(all(unix, not(target_os = "macos")))]
pub use act::perform;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod gnome;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod hyprland;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod kde;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod niri;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod portal;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod shortcut;
#[cfg(all(unix, not(target_os = "macos")))]
mod take;

#[cfg(all(unix, not(target_os = "macos")))]
pub use take::{Linux, backend, state};

pub use picture::{MAX_PNG_BYTES, fit};

use std::path::PathBuf;

/// The id of this app on the session bus and in a desktop's settings.
pub const APP_ID: &str = "dev.talialabs.talia.native";
/// Where a compositor's binding asks for a capture: the bus name, the object and its interface.
pub const CAPTURE_NAME: &str = "dev.talialabs.talia.native.SnapShot";
pub const CAPTURE_PATH: &str = "/dev/talialabs/talia/SnapShot";
pub const CAPTURE_INTERFACE: &str = "dev.talialabs.talia.SnapShot";
/// The name of the shortcut that Hyprland binds (`global`).
pub const HYPRLAND_CAPTURE_ACTION: &str = "capture-window";

/// What this session says of itself. Read once from the process; a test makes its own.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `XDG_CURRENT_DESKTOP`: names with colons between them.
    pub current_desktop: String,
    /// Inside a Flatpak or a Snap, where no desktop of these is asked directly.
    pub sandboxed: bool,
    pub session_type: Option<String>,
    pub wayland_display: Option<String>,
    pub runtime_dir: Option<PathBuf>,
    pub niri_socket: Option<PathBuf>,
    pub niri_config: Option<PathBuf>,
    pub home: PathBuf,
    pub config_home: Option<PathBuf>,
    pub data_home: Option<PathBuf>,
    /// The address of the session bus. None: no bus is asked, ever.
    pub bus: Option<String>,
    /// The folder the programs are run from; none: they are looked up in `PATH`.
    pub tools: Option<PathBuf>,
}

impl Env {
    #[must_use]
    pub fn from_process() -> Self {
        let text = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let path = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let runtime_dir = path("XDG_RUNTIME_DIR");
        let bus = text("DBUS_SESSION_BUS_ADDRESS").or_else(|| {
            let socket = runtime_dir.as_ref()?.join("bus");
            socket
                .exists()
                .then(|| format!("unix:path={}", socket.display()))
        });
        Self {
            current_desktop: text("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            sandboxed: text("FLATPAK_ID").is_some() || text("SNAP").is_some(),
            session_type: text("XDG_SESSION_TYPE"),
            wayland_display: text("WAYLAND_DISPLAY"),
            runtime_dir,
            niri_socket: path("NIRI_SOCKET"),
            niri_config: path("NIRI_CONFIG"),
            home: std::env::home_dir().unwrap_or_default(),
            config_home: path("XDG_CONFIG_HOME"),
            data_home: path("XDG_DATA_HOME"),
            bus,
            tools: None,
        }
    }

    fn names(&self, desktop: &str) -> bool {
        self.current_desktop
            .split(':')
            .any(|name| name.eq_ignore_ascii_case(desktop))
    }

    /// A program by its fixed name.
    #[must_use]
    pub fn program(&self, name: &str) -> PathBuf {
        self.tools
            .as_ref()
            .map_or_else(|| PathBuf::from(name), |folder| folder.join(name))
    }

    /// `XDG_CONFIG_HOME`, or `~/.config`.
    #[must_use]
    pub fn config_home(&self) -> PathBuf {
        self.config_home
            .clone()
            .unwrap_or_else(|| self.home.join(".config"))
    }

    /// `XDG_DATA_HOME`, or `~/.local/share`.
    #[must_use]
    pub fn data_home(&self) -> PathBuf {
        self.data_home
            .clone()
            .unwrap_or_else(|| self.home.join(".local/share"))
    }

    #[must_use]
    pub fn is_gnome(&self) -> bool {
        !self.sandboxed && self.names("gnome")
    }

    #[must_use]
    pub fn is_kde(&self) -> bool {
        !self.sandboxed && self.names("kde")
    }

    #[must_use]
    pub fn is_hyprland(&self) -> bool {
        !self.sandboxed && self.names("hyprland")
    }

    /// The socket of a Niri session (`niriSocketPath`).
    #[must_use]
    pub fn niri(&self) -> Option<&PathBuf> {
        (!self.sandboxed && self.names("niri"))
            .then_some(self.niri_socket.as_ref())
            .flatten()
    }

    /// The first desktop of `XDG_CURRENT_DESKTOP` that the page names (`linuxDesktop`).
    #[must_use]
    pub fn compositor(&self) -> Option<Compositor> {
        self.current_desktop
            .split(':')
            .find_map(|name| match name.to_ascii_lowercase().as_str() {
                "gnome" => Some(Compositor::Gnome),
                "kde" => Some(Compositor::Kde),
                "niri" => Some(Compositor::Niri),
                "hyprland" => Some(Compositor::Hyprland),
                _ => None,
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compositor {
    Gnome,
    Kde,
    Niri,
    Hyprland,
}

/// How a picture is taken (`linuxBackend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    ScreenshotPortal,
    GnomeExtension,
    Niri,
    Kde,
    Hyprland,
    /// The desktop asks the person what to capture, each time.
    Picker,
}

/// Whether this is a Wayland session (`isWaylandSession`): what the session says, or a socket of a
/// compositor in the runtime folder that somebody listens on.
#[must_use]
pub fn wayland(env: &Env) -> bool {
    let session = env.session_type.as_deref().map(str::to_ascii_lowercase);
    if session.as_deref() == Some("wayland") || env.wayland_display.is_some() {
        return true;
    }
    if session.as_deref() == Some("x11") {
        return false;
    }
    let Some(folder) = &env.runtime_dir else {
        return false;
    };
    let (Ok(sockets), Ok(entries)) = (
        std::fs::read_to_string("/proc/net/unix"),
        std::fs::read_dir(folder),
    ) else {
        return false;
    };
    let live: std::collections::HashSet<&str> = sockets
        .lines()
        .filter_map(|line| line.split_once(" /").map(|(_, path)| path))
        .collect();
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let number = name.to_str().and_then(|name| name.strip_prefix("wayland-"));
        let numbered = number
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
        let path = folder.join(&name);
        numbered
            && path
                .to_str()
                .and_then(|path| path.strip_prefix('/'))
                .is_some_and(|path| live.contains(path))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(current: &str) -> Env {
        Env {
            current_desktop: current.to_owned(),
            niri_socket: Some("/run/niri.sock".into()),
            ..Env::default()
        }
    }

    #[test]
    fn a_desktop_is_told_by_its_name_and_never_inside_a_sandbox() {
        assert!(env("ubuntu:GNOME").is_gnome());
        assert!(env("KDE").is_kde());
        assert!(env("Hyprland").is_hyprland());
        assert_eq!(env("niri").niri(), Some(&PathBuf::from("/run/niri.sock")));
        assert_eq!(env("sway").niri(), None);
        assert_eq!(env("ubuntu:GNOME").compositor(), Some(Compositor::Gnome));
        assert_eq!(env("sway").compositor(), None);
        let boxed = Env {
            sandboxed: true,
            ..env("niri:GNOME:KDE:Hyprland")
        };
        assert!(!boxed.is_gnome() && !boxed.is_kde() && !boxed.is_hyprland());
        assert_eq!(boxed.niri(), None);
    }

    #[test]
    fn a_session_is_wayland_when_it_says_so() {
        let said = |session: Option<&str>, display: Option<&str>| {
            wayland(&Env {
                session_type: session.map(str::to_owned),
                wayland_display: display.map(str::to_owned),
                ..Env::default()
            })
        };
        assert!(said(Some("Wayland"), None));
        assert!(said(Some("x11"), Some("wayland-0")));
        assert!(!said(Some("x11"), None));
        assert!(!said(None, None));
    }

    #[test]
    fn a_session_without_a_word_is_wayland_when_a_compositor_listens() {
        let folder = tempfile::tempdir().expect("a folder");
        let env = Env {
            runtime_dir: Some(folder.path().to_owned()),
            ..Env::default()
        };
        // A file of that name is no socket.
        std::fs::write(folder.path().join("wayland-1"), "").expect("a file");
        assert!(!wayland(&env));
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _listening =
                std::os::unix::net::UnixListener::bind(folder.path().join("wayland-0"))
                    .expect("a socket");
            assert!(wayland(&env));
        }
    }
}
