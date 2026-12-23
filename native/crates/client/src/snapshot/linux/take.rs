//! The Linux way of [`Desktop`]: the backend of this session, and what it says of itself.

use std::time::Duration;

use rune_dbus::Connection;

use super::{Backend, Env, gnome, hyprland, kde, niri, portal, setup};
use crate::snapshot::{Ask, Desktop, Failure, Taken};

#[derive(Debug, Clone)]
pub struct Linux {
    pub env: Env,
}

/// How long a call on the bus may take.
pub(super) const CALL: Duration = Duration::from_secs(5);

/// A connection to the session bus that [`Env`] names, and never to another.
pub(super) fn connect(env: &Env) -> Result<Connection, Failure> {
    let address = env
        .bus
        .as_deref()
        .ok_or_else(|| Failure::Failed("no session bus".to_owned()))?;
    Connection::connect_address(address, CALL).map_err(|error| Failure::Failed(error.to_string()))
}

/// How this session's pictures are taken (`LinuxCaptureConnection.backend`).
///
/// # Errors
/// When the bus that has to be asked cannot be.
pub fn backend(env: &Env) -> Result<Backend, Failure> {
    if env.is_hyprland() {
        return Ok(Backend::Hyprland);
    }
    if env.niri().is_some() {
        return Ok(Backend::Niri);
    }
    let bus = connect(env)?;
    if env.is_kde() && kde::version(&bus)?.is_some_and(|version| version >= 2) {
        return Ok(Backend::Kde);
    }
    // A portal that refuses the name may still take pictures.
    if !env.sandboxed
        && let Err(refused) = portal::register(env, &bus)
    {
        eprintln!("talia: registering with {refused}");
    }
    if portal::takes_the_active_window(&bus)? {
        return Ok(Backend::ScreenshotPortal);
    }
    if env.is_gnome() && matches!(gnome::version(&bus)?, Some(1 | 2)) {
        return Ok(Backend::GnomeExtension);
    }
    Ok(Backend::Picker)
}

/// What the page is told of this desktop, without the shortcut: who holds that adds it.
#[must_use]
pub fn state(env: &Env) -> setup::State {
    let mut state = setup::State {
        mode: setup::Mode::Portal,
        desktop: env.compositor(),
        ..setup::State::default()
    };
    match backend(env) {
        Ok(backend) => state.backend = Some(backend),
        Err(failure) => {
            eprintln!("talia: capture support: {failure}");
            state.message = Some(
                "Could not check desktop capture support. Check your desktop session and try again."
                    .to_owned(),
            );
        }
    }
    match state.backend {
        Some(Backend::Niri) => {
            if let Err(why) = niri::check(env) {
                state.message = Some(why);
            }
            state.shortcut_config_path = Some(super::config::niri_path(env));
        }
        Some(Backend::Hyprland) => {
            state.hyprland = Some(hyprland::state(env));
            let shortcut = super::config::hyprland_shortcut(env);
            state.shortcut_binding = Some(shortcut.binding);
            state.shortcut_config_path = Some(shortcut.path);
        }
        Some(Backend::Kde) => state.kde = Some(kde::state(env)),
        _ => {}
    }
    if state.backend == Some(Backend::Niri) {
        state.shortcut_binding = Some(super::keys::niri_binding(super::APP_ID));
    }
    if env.is_gnome() {
        state.gnome = Some(gnome::state(env));
    }
    state
}

impl Desktop for Linux {
    fn linux(&self) -> Option<&Env> {
        Some(&self.env)
    }

    fn take(&self, ask: &Ask) -> Result<Taken, Failure> {
        let env = &self.env;
        match backend(env)? {
            Backend::Hyprland => hyprland::take(env, ask),
            Backend::Niri => niri::take(env, ask),
            Backend::Kde => kde::take(env, ask),
            Backend::ScreenshotPortal => portal::take(env, ask),
            Backend::GnomeExtension => gnome::take(env, ask),
            Backend::Picker => portal::pick(env, ask),
        }
    }
}
