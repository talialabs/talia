//! What SnapShots is set to on this device (`SnapShotSettings`): the switch, the global shortcut,
//! the set-up, and the sound of a capture. The page is [`crate::snapshot_settings_view`].

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::privacy::{self, Permission};
use rune::{AudioClip, AudioClipPlayer, Shortcut, ShortcutError, Tx, WakeKey};
use rune_kit::ShortcutRecorderState;
use serde_json::{Value, json};
use talia_native_client::client::Action;
use talia_native_client::preferences::Device;
use talia_native_client::shortcuts::Rule;
use talia_native_client::shortcuts::page::COMMANDS;
use talia_native_client::snapshot::{Ask, Desktop, Failure};
use talia_native_client::time::Millis;

use super::settings::Page;
use super::{App, Main, Notice};

pub const ENABLED: &str = "snapShotEnabled";
pub const SHORTCUT: &str = "snapShotShortcut";
pub const PLAY_SOUND: &str = "snapShotPlaySound";
pub const SOUND: &str = "snapShotSound";
pub const FLASH: &str = "snapShotFlash";
/// Kept while the set-up is open over a question of the system's, which may end this app:
/// whether SnapShots were on before it (`snapShotSetupResume.ts`).
pub const RESUME: &str = "snapShotSetupResume";
pub const ANIMATIONS: &str = "snapShotAnimations";
pub const INCLUDE_TEXT: &str = "snapShotIncludeAccessibility";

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
    /// Captured windows move into the draft.
    pub animations: bool,
    /// The captured window's text goes with its picture.
    pub text: bool,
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
            animations: unless_off(ANIMATIONS),
            text: unless_off(INCLUDE_TEXT),
            sound: unless_off(PLAY_SOUND).then_some(sound),
            shortcut: shortcut.parse().ok(),
        }
    }
}

/// Whether the system still has to allow `desktop` to read a window's text.
pub(crate) fn lacks_text_leave(desktop: &dyn Desktop) -> bool {
    desktop.text_needs_leave() && !privacy::status(Permission::Accessibility).is_granted()
}

/// Why `chord` is not taken as the shortcut (`snapShotShortcutSystemConflict`,
/// `snapShotKeybindingConflict`): the system holds a global one from every program.
#[must_use]
pub fn unfit(chord: &Shortcut, rules: &[Rule]) -> Option<String> {
    unfit_on(cfg!(target_os = "macos"), chord, rules)
}

/// The same on a Mac or elsewhere, whichever this runs on.
#[must_use]
pub fn unfit_on(mac: bool, chord: &Shortcut, rules: &[Rule]) -> Option<String> {
    let held = chord.modifiers();
    // Super is ⌘ on the Mac; `cmd` is Ctrl elsewhere.
    let meta = held.logo;
    if !(meta || held.ctrl || held.alt) {
        return Some("Try a shortcut such as Ctrl+Shift+2.".to_owned());
    }
    let spelled = chord.to_string();
    let key = spelled.rsplit('+').next().unwrap_or_default();
    if [meta, held.ctrl, held.alt, held.shift]
        .iter()
        .filter(|on| **on)
        .count()
        == 1
    {
        let action = match key {
            "a" => "Select All",
            "bracketleft" => "Back",
            "bracketright" => "Forward",
            "c" => "Copy",
            "f" => "Find",
            "n" => "New",
            "o" => "Open",
            "p" => "Print",
            "q" => "Quit",
            "s" => "Save",
            "t" => "New Tab",
            "v" => "Paste",
            "w" => "Close Window",
            "x" => "Cut",
            "z" => "Undo",
            _ => "",
        };
        if meta && !action.is_empty() {
            return Some(format!("This shortcut is {action} in most apps."));
        }
        if held.ctrl && matches!(key, "c" | "d" | "z") {
            return Some("This shortcut controls running commands in terminals.".to_owned());
        }
        if held.alt && key == "tab" {
            return Some("The system uses Alt+Tab to switch apps.".to_owned());
        }
        if meta && key == "space" {
            return Some("The system already uses this shortcut.".to_owned());
        }
    }
    let plain = |key: &str| {
        let key = match key {
            " " => "space",
            "esc" => "escape",
            // Rune's names of the symbol keys; talia's rules write the symbol.
            "backquote" => "`",
            "backslash" => "\\",
            "bracketleft" => "[",
            "bracketright" => "]",
            "comma" => ",",
            "equal" => "=",
            "minus" => "-",
            "period" => ".",
            "quote" => "'",
            "semicolon" => ";",
            "slash" => "/",
            other => other,
        };
        key.strip_prefix("arrow").unwrap_or(key).to_owned()
    };
    // The menu bar's own entries are no bindings, and the Mac's menus have theirs. On Linux there
    // is no such menu, and Super belongs to the desktop.
    if mac && meta && !held.alt && !held.shift {
        let entry = match (held.ctrl, plain(key).as_str()) {
            (false, ",") => "Settings",
            (false, "0") => "Actual Size",
            (false, "=") => "Zoom In",
            (false, "-") => "Zoom Out",
            (false, "h") => "Hide",
            (false, "m") => "Minimize",
            (true, "f") => "Toggle Full Screen",
            _ => "",
        };
        if !entry.is_empty() {
            return Some(format!("talia already uses this for \"{entry}\"."));
        }
    }
    // `mod` is ⌘ on the Mac; elsewhere it is Ctrl, and Super is kept clear as well.
    let elsewhere = !mac;
    let taken = rules.iter().find(|rule| {
        let binding = &rule.shortcut;
        let as_super = (binding.meta || binding.primary) == meta && binding.ctrl == held.ctrl;
        let as_ctrl = binding.meta == meta && (binding.ctrl || binding.primary) == held.ctrl;
        (as_super || elsewhere && as_ctrl)
            && binding.alt == held.alt
            && binding.shift == held.shift
            && plain(&binding.key) == plain(key)
    })?;
    let id = taken.command.as_str();
    let known = COMMANDS.iter().find(|(known, _)| *known == id);
    let command = known.map_or(id, |(_, name)| name);
    Some(format!("talia already uses this for \"{command}\"."))
}

/// Where the global shortcut goes; a test stands one in. It answers with
/// [`App::snapshot_shortcut_bound`], at once or later.
pub trait Hotkeys: Send + Sync {
    /// Takes `chord` and only then lets go of the one held; a refused one leaves that one. None
    /// lets go. In the order asked.
    fn bind(&self, chord: Option<Shortcut>);

    /// The system refused the shortcut, or took it back, and the page says that none is set: none
    /// is to be held. One who keeps a refused one so that its permissions can be opened keeps it.
    fn give_up(&self) {
        self.bind(None);
    }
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

/// "Test capture" of the set-up, where its answer comes. Each is numbered by the set-up's step it
/// was asked from, so that a late answer finds nothing.
#[derive(Default)]
pub(crate) struct Tries {
    running: Option<u32>,
    ended: Option<(u32, Result<(), String>)>,
}

/// How often the Mac is asked whether the answer has come (upstream's permission poll).
const LOOK_AGAIN: Millis = 1500;
const WAKE: WakeKey = WakeKey::new(211);

/// Looks for the answer while a row of the set-up waits for one.
pub(super) fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    // The main screen may open long after the start: behind the Keychain, or a held lock.
    let mut opened = false;
    if !app.snap.resumed && app.main().is_some() {
        app.resume_snapshot_setup();
        opened = app.snap.step.is_some();
    }
    if app.snap.step != Some(Step::Access) || app.snap.asked.is_empty() {
        return opened;
    }
    let before = app.snap.asked.len();
    app.snap
        .asked
        .retain(|which, _| !privacy::status(*which).is_granted());
    let answered = app.snap.asked.len() < before;
    if answered {
        app.sync_snapshot_shortcut();
    }
    if !app.snap.asked.is_empty() {
        tx.wake_at_unix_key(WAKE, now + LOOK_AGAIN);
    }
    answered || opened
}

#[derive(Default)]
pub struct State {
    /// The set-up dialog's step, while it is open.
    pub step: Option<Step>,
    /// SnapShots was on before the set-up opened, so closing it leaves it on.
    was_on: bool,
    /// Counts the steps of the set-up that were shown.
    shown: u32,
    pub recorder: ShortcutRecorderState,
    /// The chord last asked of the system.
    wanted: Option<Shortcut>,
    /// The chord the system gave.
    held: Option<Shortcut>,
    /// The chord just recorded, kept once the system gives it.
    choosing: Option<Shortcut>,
    pub bound: Bound,
    players: [Option<AudioClipPlayer>; 2],
    /// The sound last played, or that would have been with no device to play it.
    pub played: Option<Sound>,
    /// What only Linux has.
    pub linux: super::snapshot_linux::State,
    /// The permissions whose "Allow" was pressed in this set-up and that the Mac has not said
    /// yes to since: whether System Settings could be opened for each.
    pub(crate) asked: BTreeMap<Permission, bool>,
    /// A set-up kept over a restart has been looked for, on a screen that could show it.
    resumed: bool,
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
        // Without the leave to look, the key would be taken from every program for nothing.
        let may = self.snapshots.as_deref().is_some_and(|desktop| {
            !desktop.needs_screen_recording()
                || privacy::status(Permission::ScreenRecording).is_granted()
        });
        let chord = self.snap.choosing.clone().or(choices.shortcut);
        let wanted = chord.clone().filter(|_| may && choices.enabled);
        if wanted.is_none() {
            self.snap.choosing = None;
        }
        if !self.snap.recorder.is_recording() {
            self.snap.recorder = ShortcutRecorderState::new(chord);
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
        if result.is_ok() {
            self.snap.held.clone_from(&chord);
        }
        // Another was chosen meanwhile.
        if chord != self.snap.wanted {
            return;
        }
        let chosen = self.snap.choosing.take().is_some();
        self.snap.bound = match result {
            _ if chord.is_none() => Bound::Off,
            Ok(()) => {
                self.forget_snapshot_refusal();
                if chosen {
                    self.keep_chord(chord.as_ref());
                }
                Bound::On
            }
            Err(error) => match self.snap.held.clone() {
                // The one before it still works, and stays.
                Some(before) if chosen => {
                    self.keep_chord(Some(&before));
                    self.snap.wanted = Some(before.clone());
                    self.snap.recorder = ShortcutRecorderState::new(Some(before));
                    if let Some(main) = self.main_mut() {
                        main.refuse_snapshot_shortcut(error);
                    }
                    Bound::On
                }
                _ => {
                    if chosen {
                        let saved = Choices::of(&self.snapshot_device()).shortcut;
                        self.snap.wanted.clone_from(&saved);
                        self.snap.recorder = ShortcutRecorderState::new(saved);
                    }
                    // The page says it is not set, so none is held either.
                    if self.snap.held.take().is_some()
                        && let Some(hotkeys) = &self.hotkeys
                    {
                        hotkeys.give_up();
                    }
                    // Recording the same chord again tries it again.
                    self.snap.recorder.mark_unregistered();
                    Bound::Failed(error)
                }
            },
        };
    }

    fn forget_snapshot_refusal(&mut self) {
        if let Some(main) = self.main_mut() {
            main.forget_snapshot_refusal();
        }
    }

    fn keep_snapshot(&mut self, key: &str, value: Value) {
        if let Some(main) = self.main_mut() {
            main.keep_preference(key, value);
        }
    }

    fn keep_chord(&mut self, chord: Option<&Shortcut>) {
        let words = chord.map(ToString::to_string).unwrap_or_default();
        self.keep_snapshot(SHORTCUT, json!(words));
    }

    /// The recorder's answer. A chord is kept once the system has given it; where none is asked
    /// for, at once.
    pub fn set_snapshot_shortcut(&mut self, chord: Option<&Shortcut>) {
        self.forget_snapshot_refusal();
        // A change shown for other keys is not the one to save.
        self.snap.linux.preview = None;
        self.snap.linux.applied = None;
        self.snap.choosing = chord.cloned();
        self.sync_snapshot_shortcut();
        // Not asked for: SnapShots are off, or may not look, or it is cleared.
        if self.snap.choosing.is_none() || self.hotkeys.is_none() {
            self.snap.choosing = None;
            self.keep_chord(chord);
            self.sync_snapshot_shortcut();
        } else if self.snap.bound == Bound::On {
            // The one that is held already.
            self.snap.choosing = None;
            self.keep_chord(chord);
        }
    }

    /// The switch. Turning it on opens the set-up.
    pub fn set_snapshots_enabled(&mut self, on: bool) {
        self.keep_snapshot(ENABLED, json!(on));
        self.keep_snapshot(RESUME, Value::Null);
        self.snap.step = None;
        self.snap.asked.clear();
        self.forget_snapshot_refusal();
        self.sync_snapshot_shortcut();
        if on {
            self.open_snapshot_setup(Step::Access, false);
        }
    }

    pub fn open_snapshot_setup(&mut self, step: Step, was_on: bool) {
        self.forget_snapshot_setup();
        self.snap.step = Some(step);
        self.snap.shown += 1;
        self.snap.was_on = was_on;
        self.sync_snapshot_shortcut();
    }

    /// Closes the set-up. Left unfinished, a first one turns SnapShots off again
    /// (`captureSetupShouldDisableOnClose`).
    pub fn close_snapshot_setup(&mut self, finished: bool) {
        self.forget_snapshot_setup();
        self.snap.step = None;
        self.snap.shown += 1;
        self.keep_snapshot(RESUME, Value::Null);
        self.snap.asked.clear();
        if !finished && !self.snap.was_on {
            self.keep_snapshot(ENABLED, json!(false));
            self.sync_snapshot_shortcut();
        }
    }

    /// The step the set-up shows: a test capture that worked goes on to the shortcut.
    #[must_use]
    pub fn snapshot_step(&self) -> Option<Step> {
        let passed = self.main().is_some_and(|main| {
            let ended = main.snapshot_tried(self.snap.shown);
            matches!(ended, Some(Ok(())))
        });
        match self.snap.step {
            Some(Step::Access) if passed => Some(Step::Shortcut),
            step => step,
        }
    }

    /// Why the step's test capture failed.
    #[must_use]
    pub fn snapshot_test_failure(&self) -> Option<&str> {
        match self.main()?.snapshot_tried(self.snap.shown) {
            Some(Err(why)) => Some(why),
            _ => None,
        }
    }

    #[must_use]
    pub fn snapshot_testing(&self) -> bool {
        (self.main()).is_some_and(|main| main.snapshot_trying(self.snap.shown))
    }

    /// Before the system is asked for something: on a Mac it may end this app for it.
    pub fn keep_snapshot_setup(&mut self) {
        let mac = (self.snapshots.as_deref()).is_some_and(|one| one.needs_screen_recording());
        if mac && self.snap.step.is_some() {
            // This run's own set-up: there is nothing to open again.
            self.snap.resumed = true;
            let was = if self.snap.was_on {
                "enabled"
            } else {
                "disabled"
            };
            self.keep_snapshot(RESUME, json!(was));
        }
    }

    /// At the start: a set-up that the app was ended in is opened again.
    pub fn resume_snapshot_setup(&mut self) {
        let mac = (self.snapshots.as_deref()).is_some_and(|one| one.needs_screen_recording());
        // Once: what is kept after this is this run's own set-up.
        self.snap.resumed = self.main().is_some();
        let was_on = match self.snapshot_device().value(RESUME).as_str() {
            Some("enabled") => true,
            Some("disabled") => false,
            _ => return,
        };
        let Some(main) = self.main_mut().filter(|_| mac) else {
            return;
        };
        main.open_settings(Page::SnapShots);
        self.open_snapshot_setup(Step::Access, was_on);
    }

    /// "Test capture and continue" (`test-mac-capture`): the front window is taken and thrown
    /// away.
    pub fn test_snapshot_capture(&mut self) {
        let Some(desktop) = self.snapshots.clone() else {
            return;
        };
        self.keep_snapshot_setup();
        let (number, now) = (self.snap.shown, self.now);
        let running = Arc::clone(&self.capturing);
        if running.swap(true, Ordering::AcqRel) {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::warning("A snapshot is already being taken."));
            }
            return;
        }
        let flag = Arc::clone(&running);
        let asked = self
            .main_mut()
            .is_some_and(|main| main.try_snapshot(desktop, number, now, flag));
        if !asked {
            running.store(false, Ordering::Release);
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

    /// The switch of the window's text. Turning it on asks the system for the leave it needs.
    pub fn set_snapshot_text(&mut self, on: bool) {
        self.keep_snapshot(INCLUDE_TEXT, json!(on));
        let lacks = (self.snapshots.as_deref())
            .is_some_and(|desktop| desktop.can_read_text() && lacks_text_leave(desktop));
        if on && lacks {
            // The system asks once; after that only its settings change the answer.
            privacy::request(Permission::Accessibility, |_| {});
            privacy::open_privacy_settings(Permission::Accessibility).ok();
        }
    }

    /// "Play Whoosh" and "Play Click": heard without being chosen.
    pub fn play_snapshot_sound(&mut self, sound: Sound) {
        self.snap.play(Some(sound));
    }

    pub fn set_snapshot_animations(&mut self, on: bool) {
        self.keep_snapshot(ANIMATIONS, json!(on));
    }

    pub fn set_snapshot_flash(&mut self, on: bool) {
        self.keep_snapshot(FLASH, json!(on));
    }

    /// The global shortcut was pressed, at whatever app is in front.
    pub fn snapshot_pressed(&mut self) {
        // Pressed into the open recorder, it is not for a picture
        // (`setSnapShotShortcutSuppressed`). One left open on a page that is gone holds nothing.
        let page = self.main().and_then(|main| main.settings_page());
        if self.snap.recorder.is_recording() && page == Some(Page::SnapShots) {
            return;
        }
        if Choices::of(&self.snapshot_device()).enabled {
            self.take_snapshot();
        } else if let Some(main) = self.main_mut() {
            main.notify(Notice::error(NOT_ENABLED));
        } else {
            self.machines.said = Some(NOT_ENABLED.to_owned());
        }
    }
}

impl Main {
    /// False when nothing was asked for.
    fn try_snapshot(
        &mut self,
        desktop: Arc<dyn Desktop>,
        number: u32,
        now: Millis,
        running: Arc<AtomicBool>,
    ) -> bool {
        if self.settings.tries.running == Some(number) {
            return false;
        }
        self.settings.tries = Tries {
            running: Some(number),
            ended: None,
        };
        // This app is not passed over: it is the front window while it is set up.
        let ask = Ask {
            folder: std::env::temp_dir(),
            id: self.new_id("test"),
            running,
            not_process: None,
            flash: false,
            text: false,
        };
        let captured_at = talia_native_client::usage::iso(now);
        let action = move |action| Action::SnapShot {
            number: action,
            desktop,
            ask,
            captured_at,
        };
        self.ask_client(action, move |main, answer| {
            let tries = &mut main.settings.tries;
            if tries.running != Some(number) {
                return;
            }
            tries.running = None;
            // The picture is dropped here.
            let result = answer
                .map(drop)
                .map_err(|refusal| test_failure(&refusal.text));
            tries.ended = Some((number, result));
        });
        true
    }

    fn snapshot_tried(&self, number: u32) -> Option<&Result<(), String>> {
        match &self.settings.tries.ended {
            Some((of, result)) if *of == number => Some(result),
            _ => None,
        }
    }

    fn snapshot_trying(&self, number: u32) -> bool {
        self.settings.tries.running == Some(number)
    }
}

/// `DesktopSnapShotSetupError` of "test-mac-capture".
fn test_failure(refusal: &str) -> String {
    let why = if refusal == Failure::NoWindow.to_string() {
        "No window is available to capture."
    } else {
        "macOS grants Screen Recording and Accessibility to each app separately. In System \
         Settings, open Privacy & Security and check that \"talia\" is allowed for both."
    };
    format!("Could not capture a test snapshot. {why}")
}
