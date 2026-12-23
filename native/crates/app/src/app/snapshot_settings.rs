//! What SnapShots is set to on this device (`SnapShotSettings`): the switch, the global shortcut,
//! the set-up, and the sound of a capture. The page is [`crate::snapshot_settings_view`].

use rune::{AudioClip, AudioClipPlayer, Shortcut, ShortcutError};
use rune_kit::ShortcutRecorderState;
use serde_json::{Value, json};
use talia_native_client::preferences::Device;

use super::{App, Notice};

pub const ENABLED: &str = "snapShotEnabled";
pub const SHORTCUT: &str = "snapShotShortcut";
pub const PLAY_SOUND: &str = "snapShotPlaySound";
pub const SOUND: &str = "snapShotSound";
pub const FLASH: &str = "snapShotFlash";

/// Upstream's default is both Shift keys, which this app's host cannot hear.
pub const DEFAULT_SHORTCUT: &str = "ctrl+shift+2";

pub(crate) const NOT_ENABLED: &str = "Enable SnapShots in Settings first.";

const CLICK: &[u8] = include_bytes!("../../assets/snap-shot-click.mp3");
const WHOOSH: &[u8] = include_bytes!("../../assets/snap-shot-whoosh.mp3");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Whoosh,
    Click,
}

impl Sound {
    /// The web app's name of it (`snapShotSound`).
    fn name(self) -> &'static str {
        match self {
            Self::Whoosh => "soft-pop",
            Self::Click => "camera-shutter",
        }
    }
}

/// What this device chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choices {
    pub enabled: bool,
    pub flash: bool,
    /// None: no sound.
    pub sound: Option<Sound>,
    /// None: the person cleared it.
    pub shortcut: Option<Shortcut>,
}

impl Choices {
    #[must_use]
    pub fn of(device: &Device) -> Self {
        let unless_off = |key| device.value(key) != json!(false);
        let sound = match device.value(SOUND) {
            Value::String(name) if name == Sound::Click.name() => Sound::Click,
            _ => Sound::Whoosh,
        };
        let shortcut = match device.value(SHORTCUT) {
            Value::String(chord) => chord,
            _ => DEFAULT_SHORTCUT.to_owned(),
        };
        Self {
            enabled: device.on(ENABLED),
            flash: unless_off(FLASH),
            sound: unless_off(PLAY_SOUND).then_some(sound),
            shortcut: shortcut.parse().ok(),
        }
    }
}

/// Where the global shortcut goes; a test stands one in. It answers with
/// [`App::snapshot_shortcut_bound`], at once or later.
pub trait Hotkeys: Send + Sync {
    /// Lets go of the one held and takes `chord`, in the order asked.
    fn bind(&self, chord: Option<Shortcut>);
}

/// How the global shortcut stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Bound {
    /// None is asked for.
    #[default]
    Off,
    /// The system has not answered.
    Binding,
    On,
    Failed(ShortcutError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Access,
    Shortcut,
}

#[derive(Default)]
pub struct State {
    /// The set-up dialog's step, while it is open.
    pub step: Option<Step>,
    /// SnapShots was on before the set-up opened, so closing it leaves it on.
    was_on: bool,
    pub recorder: ShortcutRecorderState,
    /// The chord last asked of the system.
    wanted: Option<Shortcut>,
    pub bound: Bound,
    players: [Option<AudioClipPlayer>; 2],
    /// The sound last played, or that would have been with no device to play it.
    pub played: Option<Sound>,
}

impl State {
    #[must_use]
    pub fn was_on(&self) -> bool {
        self.was_on
    }

    pub(super) fn play(&mut self, sound: Option<Sound>) {
        let Some(sound) = sound else {
            return;
        };
        self.played = Some(sound);
        let (slot, bytes) = match sound {
            Sound::Whoosh => (0, WHOOSH),
            Sound::Click => (1, CLICK),
        };
        let player = &mut self.players[slot];
        if player.is_none() {
            // A device that does not open is tried again at the next capture.
            let clip = AudioClip::decode(bytes.to_vec()).ok();
            *player = clip.and_then(|clip| AudioClipPlayer::open(clip).ok());
        }
        if let Some(player) = player {
            player.seek_frame(0);
            player.play();
        }
    }
}

impl App {
    /// What this device chose, also before there is a server to show.
    #[must_use]
    pub fn snapshot_device(&self) -> Device {
        match self.main() {
            Some(main) => main.device().clone(),
            None => self.store.device(),
        }
    }

    /// Asks the system for the shortcut that is chosen now, or lets it go. One that was refused
    /// is asked for again.
    pub fn sync_snapshot_shortcut(&mut self) {
        let choices = Choices::of(&self.snapshot_device());
        let supported = self.snapshots.is_some();
        let wanted = choices
            .shortcut
            .clone()
            .filter(|_| supported && choices.enabled);
        if !self.snap.recorder.is_recording() {
            self.snap.recorder = ShortcutRecorderState::new(choices.shortcut);
        }
        let refused = matches!(self.snap.bound, Bound::Failed(_));
        if wanted == self.snap.wanted && !refused {
            return;
        }
        self.snap.wanted.clone_from(&wanted);
        let Some(hotkeys) = self.hotkeys.clone() else {
            self.snap.bound = Bound::Off;
            return;
        };
        self.snap.bound = if wanted.is_some() {
            Bound::Binding
        } else {
            Bound::Off
        };
        hotkeys.bind(wanted);
    }

    /// The system's answer about `chord`.
    pub fn snapshot_shortcut_bound(
        &mut self,
        chord: Option<Shortcut>,
        result: Result<(), ShortcutError>,
    ) {
        // Another was chosen meanwhile.
        if chord != self.snap.wanted {
            return;
        }
        self.snap.bound = match result {
            _ if chord.is_none() => Bound::Off,
            Ok(()) => Bound::On,
            Err(error) => {
                // Recording the same chord again tries it again.
                self.snap.recorder.mark_unregistered();
                Bound::Failed(error)
            }
        };
    }

    fn keep_snapshot(&mut self, key: &str, value: Value) {
        if let Some(main) = self.main_mut() {
            main.keep_preference(key, value);
        }
    }

    pub fn set_snapshot_shortcut(&mut self, chord: Option<&Shortcut>) {
        let words = chord.map(ToString::to_string).unwrap_or_default();
        self.keep_snapshot(SHORTCUT, json!(words));
        self.sync_snapshot_shortcut();
    }

    /// The switch. Turning it on opens the set-up.
    pub fn set_snapshots_enabled(&mut self, on: bool) {
        self.keep_snapshot(ENABLED, json!(on));
        self.snap.step = None;
        self.sync_snapshot_shortcut();
        if on {
            self.open_snapshot_setup(Step::Access, false);
        }
    }

    pub fn open_snapshot_setup(&mut self, step: Step, was_on: bool) {
        self.snap.step = Some(step);
        self.snap.was_on = was_on;
        self.sync_snapshot_shortcut();
    }

    /// Closes the set-up. Left unfinished, a first one turns SnapShots off again
    /// (`captureSetupShouldDisableOnClose`).
    pub fn close_snapshot_setup(&mut self, finished: bool) {
        self.snap.step = None;
        if !finished && !self.snap.was_on {
            self.keep_snapshot(ENABLED, json!(false));
            self.sync_snapshot_shortcut();
        }
    }

    /// The sound's choice, which plays it; none for silence.
    pub fn set_snapshot_sound(&mut self, sound: Option<Sound>) {
        self.keep_snapshot(PLAY_SOUND, json!(sound.is_some()));
        if let Some(sound) = sound {
            self.keep_snapshot(SOUND, json!(sound.name()));
            self.snap.play(Some(sound));
        }
    }

    pub fn set_snapshot_flash(&mut self, on: bool) {
        self.keep_snapshot(FLASH, json!(on));
    }

    /// The global shortcut was pressed, at whatever app is in front.
    pub fn snapshot_pressed(&mut self) {
        if Choices::of(&self.snapshot_device()).enabled {
            self.take_snapshot();
        } else if let Some(main) = self.main_mut() {
            main.notify(Notice::error(NOT_ENABLED));
        }
    }
}
