//! SnapShots on Linux: who holds the shortcut, what the desktop says of itself, and the line in
//! Niri's or Hyprland's config. All of it asks programs or the session bus, so a thread of its own
//! does it ([`talia_native_client::snapshot::linux`]).

use std::sync::Arc;
use std::sync::mpsc::Sender;

use rune::{AppHandle, Shortcut};
use talia_native_client::snapshot::linux::config::{self, Applied, Preview};
use talia_native_client::snapshot::linux::edit::Operation;
use talia_native_client::snapshot::linux::{Action, Backend, setup};

use super::App;
use super::snapshot_settings::Hotkeys;

#[derive(Default)]
pub struct State {
    /// How SnapShots stand on this desktop; none: it is not Linux, or nobody has looked yet.
    pub desktop: Option<setup::State>,
    /// How the shortcut stands, as whoever holds it last said.
    #[cfg(all(unix, not(target_os = "macos")))]
    told: setup::Shortcut,
    /// The change to the config that is shown, or why there is none.
    pub preview: Option<Result<Preview, String>>,
    /// What became of the change that was made.
    pub applied: Option<Result<Applied, String>>,
    /// Something on this desktop is being read, written or set up.
    pub busy: bool,
    /// Why the last step of the set-up failed.
    pub error: Option<String>,
    /// "Check again" was pressed, so what it found is said.
    pub checked: bool,
    /// "Advanced" is open in the set-up.
    pub advanced: bool,
    /// The line for the config is in the clipboard.
    pub copied: bool,
    /// The change that was asked for takes the shortcut out.
    pub removing: bool,
    worker: Option<Sender<Job>>,
}

#[cfg_attr(
    not(all(unix, not(target_os = "macos"))),
    allow(dead_code, reason = "only Linux has anyone to do them")
)]
enum Job {
    Bind(Option<Shortcut>),
    GiveUp,
    /// What the listener with this number said.
    Heard(u64, setup::Shortcut),
    Pressed,
    Configure,
    Check,
    Preview(config::Desktop, Operation, Option<String>, String),
    Apply(config::Desktop, String),
    Setup(Action),
}

/// Who holds the shortcut on this desktop: on Linux with Wayland this module, else the system.
#[cfg_attr(
    not(all(unix, not(target_os = "macos"))),
    allow(unused_variables, reason = "only Linux looks at the desktop")
)]
pub(crate) fn hotkeys(app: &mut App, handle: AppHandle<App>) -> Arc<dyn Hotkeys> {
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(env) = app.snapshots.as_deref().and_then(|desktop| desktop.linux()) {
        let env = env.clone();
        return worker::start(app, env, handle);
    }
    super::snapshot_keys::system(handle)
}

impl App {
    fn snapshot_job(&self, job: Job) -> bool {
        { self.snap.linux.worker.as_ref() }.is_some_and(|worker| worker.send(job).is_ok())
    }

    /// Asks the desktop how SnapShots stand on it ("Check again").
    pub fn check_snapshot_desktop(&mut self) {
        self.snapshot_job(Job::Check);
    }

    /// "Open shortcut permissions", where the desktop has such a place.
    pub fn configure_snapshot_shortcut(&mut self) {
        self.snapshot_job(Job::Configure);
    }

    /// One step of the desktop's set-up: GNOME's extension, KDE's helper.
    pub fn snapshot_setup(&mut self, action: Action) {
        self.snap.linux.error = None;
        self.snap.linux.checked = false;
        self.snap.linux.busy = self.snapshot_job(Job::Setup(action));
    }

    /// What was shown in the set-up is not of the step that is opened now.
    pub(super) fn forget_snapshot_setup(&mut self) {
        let linux = &mut self.snap.linux;
        linux.preview = None;
        linux.applied = None;
        linux.error = None;
        linux.checked = false;
        linux.advanced = false;
        linux.copied = false;
    }

    /// The compositor whose config holds the keys.
    fn snapshot_config(&self) -> Option<config::Desktop> {
        match self.snap.linux.desktop.as_ref()?.backend? {
            Backend::Niri => Some(config::Desktop::Niri),
            Backend::Hyprland => Some(config::Desktop::Hyprland),
            _ => None,
        }
    }

    /// Shows what would be written to the compositor's config. Nothing is written yet.
    pub fn preview_snapshot_config(&mut self, operation: Operation, keys: Option<String>) {
        let Some(desktop) = self.snapshot_config() else {
            return;
        };
        let Some(id) = self.main_mut().map(|main| main.new_id("capture")) else {
            return;
        };
        self.snap.linux.preview = None;
        self.snap.linux.applied = None;
        self.snap.linux.busy = self.snapshot_job(Job::Preview(desktop, operation, keys, id));
    }

    /// Writes the change that is shown, and no other.
    pub fn apply_snapshot_config(&mut self) {
        let Some(desktop) = self.snapshot_config() else {
            return;
        };
        let Some(Ok(preview)) = &self.snap.linux.preview else {
            return;
        };
        let id = preview.id.clone();
        self.snap.linux.busy = self.snapshot_job(Job::Apply(desktop, id));
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod worker {
    use std::sync::mpsc;

    use rune::ShortcutError;
    use talia_native_client::snapshot::linux::config::ShortcutConfig;
    use talia_native_client::snapshot::linux::shortcut::{self, Event, Listener};
    use talia_native_client::snapshot::linux::{Env, keys, perform, state};

    use super::*;

    struct Jobs(Sender<Job>);

    impl Hotkeys for Jobs {
        fn bind(&self, chord: Option<Shortcut>) {
            // The thread lives as long as the app.
            self.0.send(Job::Bind(chord)).ok();
        }

        fn give_up(&self) {
            self.0.send(Job::GiveUp).ok();
        }
    }

    /// Rune's names of the symbol keys; the desktops' rules write the symbol.
    fn plain(key: &str) -> &str {
        match key {
            "space" => " ",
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
        }
    }

    pub(super) fn chord(chord: &Shortcut) -> keys::Chord {
        let held = chord.modifiers();
        let spelled = chord.to_string();
        let key = spelled.rsplit('+').next().unwrap_or_default();
        keys::Chord {
            key: plain(key).to_owned(),
            meta: held.logo,
            ctrl: held.ctrl,
            shift: held.shift,
            alt: held.alt,
            primary: false,
        }
    }

    /// [`shortcut::listen`], or a test's stand-in for it.
    type Listen = Box<dyn Fn(&Env, &keys::Chord, shortcut::Events) -> Listener + Send>;

    struct Worker {
        listen: Listen,
        env: Env,
        handle: AppHandle<App>,
        jobs: Sender<Job>,
        held: Option<(Shortcut, Listener)>,
        /// The chord asked for that is not answered yet, and the one held before it.
        asked: Option<(Shortcut, Option<Shortcut>)>,
        /// Which listener is the one of now.
        number: u64,
        /// The listener is there for "Shortcut permissions", and its keys do not work.
        refused: bool,
        /// The listener is of the chord held before one that was just refused.
        restored: bool,
        config: ShortcutConfig,
    }

    impl Worker {
        /// Where the keys are the config's and talia only listens for the call.
        fn any_keys_do(&self) -> bool {
            self.env.niri().is_some() && !self.env.is_hyprland()
        }

        fn answer(&self, chord: Option<Shortcut>, result: Result<(), ShortcutError>) {
            self.handle
                .update(move |app, _| app.snapshot_shortcut_bound(chord, result));
        }

        fn listen(&mut self, wanted: &Shortcut) {
            self.number += 1;
            self.refused = false;
            self.restored = false;
            let (number, jobs) = (self.number, self.jobs.clone());
            let events: shortcut::Events = Arc::new(move |event| {
                let job = match event {
                    Event::Pressed => Job::Pressed,
                    Event::State(said) => Job::Heard(number, said),
                };
                jobs.send(job).ok();
            });
            let listener = (self.listen)(&self.env, &chord(wanted), events);
            self.held = Some((wanted.clone(), listener));
        }

        fn bind(&mut self, wanted: Option<Shortcut>) {
            let Some(wanted) = wanted else {
                self.held = None;
                self.asked = None;
                self.number += 1;
                self.refused = false;
                self.restored = false;
                self.told(setup::Shortcut::default());
                self.answer(None, Ok(()));
                return;
            };
            let any_keys = self.any_keys_do();
            if let Some((chord, _)) = &mut self.held
                && (*chord == wanted || any_keys)
                && self.asked.is_none()
                && !self.refused
            {
                *chord = wanted.clone();
                self.answer(Some(wanted), Ok(()));
                return;
            }
            // One that did not work is nothing to go back to.
            let before = self.held.take().filter(|_| !self.refused);
            let before = before.map(|(chord, _)| chord);
            self.asked = Some((wanted.clone(), before));
            self.listen(&wanted);
        }

        fn heard(&mut self, said: setup::Shortcut) {
            let works = said.registered || said.action_registered == Some(true);
            let failed = !works && !said.pending;
            let why = said.message.clone().unwrap_or_default();
            self.told(said);
            if let Some((wanted, before)) = self.asked.clone() {
                if works {
                    self.asked = None;
                    self.answer(Some(wanted), Ok(()));
                } else if failed {
                    self.asked = None;
                    // The app says that the one before still works: it must be listened for.
                    match before.filter(|_| !self.any_keys_do()) {
                        Some(before) => {
                            self.held = None;
                            self.listen(&before);
                            self.restored = true;
                        }
                        None => self.refused = true,
                    }
                    self.answer(Some(wanted), Err(ShortcutError::Backend(why)));
                }
            } else if let Some((chord, _)) = &self.held {
                let chord = chord.clone();
                if failed && !self.refused {
                    // It worked and no longer does.
                    self.restored = false;
                    // Kept: keys may be given in the desktop's own settings.
                    self.refused = true;
                    self.answer(Some(chord), Err(ShortcutError::Backend(why)));
                } else if works && self.refused {
                    // Allowed, or given keys, after all.
                    self.refused = false;
                    self.answer(Some(chord), Ok(()));
                }
            }
        }

        /// The page's words of the shortcut.
        fn told(&self, said: setup::Shortcut) {
            self.handle.update(move |app, _| {
                if let Some(desktop) = &mut app.snap.linux.desktop {
                    desktop.shortcut = said.clone();
                }
                app.snap.linux.told = said;
            });
        }

        fn check(&self) {
            let found = state(&self.env);
            self.handle.update(move |app, _| {
                let shortcut = app.snap.linux.told.clone();
                app.snap.linux.desktop = Some(setup::State { shortcut, ..found });
            });
        }

        fn work(&mut self, job: Job) {
            match job {
                Job::Bind(wanted) => self.bind(wanted),
                // A refused one stays, with what the desktop said of it. Only the one that was
                // taken up again is let go of.
                Job::GiveUp if self.restored => self.bind(None),
                Job::GiveUp => {}
                Job::Heard(number, said) if number == self.number => self.heard(said),
                Job::Heard(..) => {}
                Job::Pressed => {
                    self.handle.update(|app, _| app.snapshot_pressed());
                }
                Job::Configure => {
                    if let Some((_, listener)) = &self.held {
                        listener.configure();
                    }
                }
                Job::Check => self.check(),
                Job::Setup(action) => {
                    let failed = perform(&self.env, action).err();
                    self.check();
                    self.handle.update(move |app, _| {
                        app.snap.linux.error = failed;
                        app.snap.linux.busy = false;
                    });
                }
                Job::Preview(desktop, operation, chosen, id) => {
                    let path = config::default_path(&self.env, desktop);
                    let shown = self
                        .config
                        .preview(desktop, &path, operation, chosen.as_deref(), &id)
                        .map_err(|error| error.0);
                    self.handle.update(move |app, _| {
                        app.snap.linux.preview = Some(shown);
                        app.snap.linux.busy = false;
                    });
                }
                Job::Apply(desktop, id) => {
                    let done = self.config.apply(&id, desktop).map_err(|error| error.0);
                    self.handle.update(move |app, _| {
                        app.snap.linux.preview = None;
                        app.snap.linux.applied = Some(done);
                        app.snap.linux.busy = false;
                    });
                    self.check();
                }
            }
        }
    }

    pub(super) fn start(app: &mut App, env: Env, handle: AppHandle<App>) -> Arc<dyn Hotkeys> {
        let (send, jobs) = mpsc::channel();
        let mut worker = Worker {
            listen: Box::new(shortcut::listen),
            config: ShortcutConfig::new(env.clone()),
            env,
            handle,
            jobs: send.clone(),
            held: None,
            asked: None,
            number: 0,
            refused: false,
            restored: false,
        };
        std::thread::spawn(move || {
            // The sender in the worker keeps the channel open until the app ends.
            for job in jobs {
                worker.work(job);
            }
        });
        app.snap.linux.worker = Some(send.clone());
        send.send(Job::Check).ok();
        Arc::new(Jobs(send))
    }

    #[cfg(test)]
    mod tests {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc::Receiver;

        use rune::Runtime;
        use talia_native_client::Store;

        use super::super::super::snapshot_settings::{Bound, SHORTCUT};
        use super::*;

        /// What the stood-in desktop was asked, and what it says through.
        #[derive(Default)]
        struct Desk {
            events: Mutex<Vec<shortcut::Events>>,
            stopped: Arc<AtomicUsize>,
            permissions: Arc<AtomicUsize>,
        }

        /// The app with the real worker, run by hand: what it is sent is done between frames.
        struct Rig {
            runtime: Runtime<App>,
            worker: Worker,
            jobs: Receiver<Job>,
            desk: Arc<Desk>,
            _folder: tempfile::TempDir,
        }

        impl Rig {
            fn new() -> Self {
                let folder = tempfile::tempdir().expect("a folder");
                let now = || crate::scenes::NOW;
                let host = crate::host_with(Store::new(folder.path().to_owned()), now);
                let handle = host.handle();
                let mut runtime = host.headless_runtime(crate::SIZE, rune::Env::new(false, 1.0));
                let (_, fill) = { crate::scenes::ALL.iter() }
                    .find(|(scene, _)| *scene == "snapshot-settings-linux")
                    .expect("the scene");
                fill(&mut runtime.state);

                let (send, jobs) = mpsc::channel();
                let desk = Arc::new(Desk::default());
                let of = Arc::clone(&desk);
                let env = Env::default();
                let worker = Worker {
                    listen: Box::new(move |_, _, events| {
                        of.events.lock().expect("lock").push(events);
                        let stopped = Arc::clone(&of.stopped);
                        let permissions = Arc::clone(&of.permissions);
                        Listener::new(move || {
                            stopped.fetch_add(1, Ordering::SeqCst);
                        })
                        .with_configure(move || {
                            permissions.fetch_add(1, Ordering::SeqCst);
                        })
                    }),
                    config: ShortcutConfig::new(env.clone()),
                    env,
                    handle,
                    jobs: send.clone(),
                    held: None,
                    asked: None,
                    number: 0,
                    refused: false,
                    restored: false,
                };
                runtime.state.snap.linux.worker = Some(send.clone());
                runtime.state.hotkeys = Some(Arc::new(Jobs(send)));
                Self {
                    runtime,
                    worker,
                    jobs,
                    desk,
                    _folder: folder,
                }
            }

            /// Until neither has anything left to tell the other.
            fn settle(&mut self) {
                for _ in 0..20 {
                    self.runtime.frame(1.0 / 60.0);
                    while let Ok(job) = self.jobs.try_recv() {
                        self.worker.work(job);
                    }
                }
            }

            /// Another chord is in the preferences, and nobody recorded it.
            fn kept(&mut self, chord: &str) {
                let chord = chord.to_owned();
                self.runtime.update(move |app, _| {
                    let main = app.main_mut().expect("main");
                    main.keep_preference(SHORTCUT, serde_json::json!(chord));
                    app.sync_snapshot_shortcut();
                });
                self.settle();
            }

            /// The listener made last says this.
            fn says(&mut self, said: setup::Shortcut) {
                let events = self.desk.events.lock().expect("lock").last().cloned();
                events.expect("a listener")(Event::State(said));
                self.settle();
            }
        }

        fn works() -> setup::Shortcut {
            setup::Shortcut {
                registered: true,
                can_retry: Some(true),
                ..setup::Shortcut::default()
            }
        }

        fn lost() -> setup::Shortcut {
            setup::Shortcut {
                can_retry: Some(true),
                message: Some("No shortcut is assigned.".to_owned()),
                ..setup::Shortcut::default()
            }
        }

        #[test]
        fn a_shortcut_that_is_lost_can_still_have_its_permissions_opened() {
            let mut rig = Rig::new();
            rig.kept("ctrl+alt+s");
            rig.says(works());
            assert_eq!(rig.runtime.state.snap.bound, Bound::On);

            // The person clears the keys in the desktop's own settings.
            rig.says(lost());
            assert!(matches!(rig.runtime.state.snap.bound, Bound::Failed(_)));
            let desktop = rig.runtime.state.snap.linux.desktop.as_ref();
            assert_eq!(
                desktop.expect("a desktop").shortcut.message.as_deref(),
                Some("No shortcut is assigned.")
            );
            rig.runtime
                .update(|app, _| app.configure_snapshot_shortcut());
            rig.settle();
            assert_eq!(rig.desk.permissions.load(Ordering::SeqCst), 1);

            // And gives them again there.
            rig.says(works());
            assert_eq!(rig.runtime.state.snap.bound, Bound::On);
        }

        #[test]
        fn keys_given_in_the_desktop_s_settings_are_heard_where_it_has_no_dialog() {
            let mut rig = Rig::new();
            rig.kept("ctrl+alt+s");
            rig.says(setup::Shortcut {
                can_retry: Some(false),
                ..lost()
            });
            assert!(matches!(rig.runtime.state.snap.bound, Bound::Failed(_)));
            rig.says(setup::Shortcut {
                can_retry: Some(false),
                ..works()
            });
            assert_eq!(rig.runtime.state.snap.bound, Bound::On);
        }

        #[test]
        fn a_refusal_nobody_recorded_stops_listening_for_the_keys_before() {
            let mut rig = Rig::new();
            rig.kept("ctrl+alt+s");
            rig.says(works());
            rig.kept("ctrl+alt+d");
            rig.says(lost());
            assert!(matches!(rig.runtime.state.snap.bound, Bound::Failed(_)));
            // The first, the refused one, and the first again: none is listening.
            assert_eq!(rig.desk.events.lock().expect("lock").len(), 3);
            assert_eq!(rig.desk.stopped.load(Ordering::SeqCst), 3);
        }

        #[test]
        fn a_recorded_chord_is_spelled_as_the_desktops_spell_it() {
            let spelled = |words: &str| {
                let chord = super::chord(&words.parse::<Shortcut>().expect("a chord"));
                keys::portal_trigger(&chord).expect("a key the portal knows")
            };
            assert_eq!(spelled("ctrl+shift+2"), "CTRL+SHIFT+2");
            assert_eq!(spelled("super+alt+s"), "ALT+LOGO+S");
            assert_eq!(spelled("ctrl+minus"), "CTRL+minus");
            assert_eq!(spelled("ctrl+space"), "CTRL+space");
        }
    }
}
