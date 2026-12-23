//! The global shortcut, or what stands for it on the compositors whose config holds the keys.

use std::sync::Arc;

use super::{Env, keys::Chord, niri, portal, setup};

/// What a listener tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The keys were pressed.
    Pressed,
    /// How the shortcut stands now.
    State(setup::Shortcut),
}

pub type Events = Arc<dyn Fn(Event) + Send + Sync>;

/// Listens until it is dropped.
#[derive(Default)]
pub struct Listener {
    stop: Option<Box<dyn FnOnce() + Send>>,
    configure: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Listener {
    pub fn new(stop: impl FnOnce() + Send + 'static) -> Self {
        Self {
            stop: Some(Box::new(stop)),
            configure: None,
        }
    }

    /// For a listener that can open the desktop's own shortcut permissions.
    #[must_use]
    pub fn with_configure(mut self, configure: impl Fn() + Send + Sync + 'static) -> Self {
        self.configure = Some(Box::new(configure));
        self
    }

    /// "Open shortcut permissions"; nothing where [`Self::configures`] says no.
    pub fn configure(&self) {
        if let Some(configure) = &self.configure {
            configure();
        }
    }

    #[must_use]
    pub fn configures(&self) -> bool {
        self.configure.is_some()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener").finish_non_exhaustive()
    }
}

/// Starts listening, without blocking: Niri's binding calls the app on the bus; elsewhere the
/// portal holds the shortcut, under the config's name on Hyprland.
#[must_use]
pub fn listen(env: &Env, chord: &Chord, events: Events) -> Listener {
    if env.niri().is_some() && !env.is_hyprland() {
        niri::listen(env, events)
    } else {
        portal::shortcut(env, chord, env.is_hyprland(), events)
    }
}
