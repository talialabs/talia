//! Devices in the panel: the state, and what changes it.
//!
//! The server says which phones, simulators and emulators there are and which threads have them
//! open. The panel has one tab that lists them and one for each that is open; only the device whose
//! tab is shown is watched, and its pictures are painted into [`Live::picture`] by themselves, so
//! that a new one draws the image again and nothing else.

use rune::Ime;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use rune::Pixels;
use talia_native_client::Refusal;
use talia_native_client::browser::stream::{REFUSED, Seen};
use talia_native_client::browser_record::Tap;
use talia_native_client::client::Action;
use talia_native_client::devices::input::{
    self, Button, Held, Key, Protocol, Screen as Config, Touch,
};
use talia_native_client::devices::screen::{AWAY, BACK, Draw, Paint, SAVE, Screen as Watched};
use talia_native_client::devices::{self, Configure, Device, HostKind, Platform, Service, Target};
use talia_native_client::time::Millis;

use super::Main;
use super::right::Surface;

/// The numbers of watched screens start here, apart from the browser's.
pub const WATCHES: u64 = 1 << 32;
/// A second press of Home within this opens the app switcher.
const DOUBLE_HOME: Millis = 400;
/// The list's "Float over chat": a device that is opened goes over the chat. The web app's key.
pub const FLOAT_OVER: &str = "t3code:devices:float-over-chat";
/// A picture is read no larger than this.
const DECODE: u32 = 2_800;

/// A tab of the panel that shows one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceTab {
    pub target: Target,
    pub platform: Platform,
    pub name: String,
}

impl DeviceTab {
    #[must_use]
    pub fn of(device: &Device) -> Self {
        Self {
            target: device.target(),
            platform: device.platform,
            name: device.name.clone(),
        }
    }
}

/// The device in a thread's panel.
#[derive(Default)]
pub struct Shown {
    /// The room for its screen, as it was last laid out.
    pub room: (f32, f32),
    pub folding: super::devices_fold::Folding,
    /// Its screen has the keyboard.
    pub typing: bool,
    /// What an input method has composed so far for an emulator.
    pub composing: Option<String>,
    pub live: Option<Live>,
    pub tools: super::devices_tools::Shown,
}

/// The device that is watched. Panes that show the same device share one stream: each has its own
/// of these, with the same number and picture.
pub struct Live {
    pub thread: String,
    pub target: Target,
    pub platform: Platform,
    protocol: Protocol,
    number: u64,
    /// The screen has been told that the window is behind others.
    away: bool,
    pub picture: Pixels,
    /// Where the pictures also go while the screen is recorded.
    pub(super) tap: Tap,
    /// The picture's size as shown, once there is one.
    pub size: Option<(u32, u32)>,
    /// The input socket takes what is sent.
    pub input: bool,
    /// Why it does not, once it was lost.
    pub lost: Option<String>,
    /// Why there are no pictures.
    pub error: Option<String>,
    /// Why there is one picture a second instead of the video.
    pub slow: Option<String>,
    pub(super) screen: Option<Config>,
    /// A finger is on the screen, and where it was last.
    finger: Option<(f64, f64)>,
    last_home: Option<Millis>,
    /// A screenshot is being saved.
    pub saving: bool,
}

impl Live {
    /// The socket's number.
    pub(super) fn number(&self) -> u64 {
        self.number
    }
}

/// Which of the tab's little menus is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOf {
    Host,
    Turn,
    More,
}

/// A device that is being opened from the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub thread: String,
    pub device: Device,
}

#[derive(Default)]
pub struct State {
    following: bool,
    pub service: Option<Service>,
    /// The sessions of the snapshot before, by thread, device and time of opening.
    seen: Option<HashSet<String>>,
    /// The tabs of devices that the user closed, by thread.
    closed: HashSet<(String, String)>,
    /// Opens asked for here, which the reply shows by itself.
    mine: HashSet<(String, Target)>,
    /// The host chosen in the list.
    pub host: Option<String>,
    pub pending: Option<Pending>,
    /// The last failure of a thread's opening, powering off or screenshot.
    errors: HashMap<String, String>,
    pub stopping: HashSet<Target>,
    /// The box of a host that was put away, by its words.
    pub dismissed_note: String,
    /// Warnings about a host that were put away, by their words.
    pub dismissed: HashSet<String>,
    /// The step of the setup.
    pub step: u8,
    /// What the setup waits for.
    pub configuring: Option<Configure>,
    pub checking: bool,
    /// The host whose tools were asked to start again.
    pub retrying: Option<String>,
    /// A device's tab whose name is being written over.
    pub renaming: Option<super::devices_rename::Renaming>,
    pub menu: Option<MenuOf>,
    /// The devices were asked for again since they were last looked at.
    probed: bool,
    watches: u64,
    /// The last screenshot that was saved.
    pub saved: Option<PathBuf>,
    /// Where screenshots go. None: the Downloads folder, or the home folder.
    pub downloads: Option<PathBuf>,
}

/// Reads a picture of the screen, turns it and hands it to the image that shows it.
fn painter(into: Pixels, tap: Tap) -> Paint {
    Arc::new(move |picture: &[u8], turn: u16| {
        let decoded = super::conversation::decode(picture, DECODE, DECODE)?;
        let (size, rgba) = turned(decoded.size, decoded.rgba, turn);
        tap.seen_pixels(&rgba, size);
        into.set(size.0, size.1, rgba);
        Some(size)
    })
}

/// Turned clockwise by a quarter, a half or three quarters.
fn turned(size: (u32, u32), rgba: Vec<u8>, turn: u16) -> ((u32, u32), Vec<u8>) {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let from = |x: usize, y: usize| {
        // Where the pixel at x, y of the result was.
        let (x, y) = match turn {
            90 => (y, height - 1 - x),
            180 => (width - 1 - x, height - 1 - y),
            270 => (width - 1 - y, x),
            _ => (x, y),
        };
        (y * width + x) * 4
    };
    if !matches!(turn, 90 | 180 | 270) || rgba.len() != width * height * 4 {
        return (size, rgba);
    }
    let out = if turn == 180 { size } else { (size.1, size.0) };
    let mut result = Vec::with_capacity(rgba.len());
    for y in 0..out.1 as usize {
        for x in 0..out.0 as usize {
            let at = from(x, y);
            result.extend_from_slice(&rgba[at..at + 4]);
        }
    }
    (out, result)
}

/// Puts a picture of the video, turned, where it is shown.
fn drawer(into: Pixels, tap: Tap) -> Draw {
    std::sync::Arc::new(move |width, height, rgba, turn| {
        let (size, rgba) = turned((width, height), rgba, turn);
        tap.seen_pixels(&rgba, size);
        into.set(size.0, size.1, rgba);
        size
    })
}

fn session_key(one: &devices::Opened) -> String {
    format!("{}:{}:{}:{}", one.thread, one.host, one.device, one.at)
}

impl Main {
    /// Asks for and follows what the panes show now. Cheap when nothing changed.
    pub fn sync_devices(&mut self) {
        if !self.devices.following && self.view.shell.loaded {
            self.devices.following = true;
            self.follow(devices::follow_state(), |main, news| {
                main.devices_news(news)
            });
        }
        let shown = self.of_all_panes(|main| match main.surface() {
            Some(Surface::Device(tab)) => Some((main.pane(), tab.clone())),
            _ => None,
        });
        if shown.iter().all(Option::is_none) {
            self.devices.probed = false;
        } else if !self.devices.probed
            && let Some(service) = &self.devices.service
            && service.status != devices::Status::Disabled
        {
            // Other machines say what they can only once they are asked.
            self.devices.probed = true;
            self.call(devices::list_again(), |_, _| {});
        }
        self.every_pane(|main| {
            let mut shown = shown.iter().flatten();
            let own = shown.find(|(pane, _)| *pane == main.pane());
            let own = own.and_then(|(_, tab)| tab.clone());
            main.settle_float();
            let own = own.or_else(|| main.floating_device().cloned());
            main.watch_device(own);
            main.sync_device_tools();
            main.sync_device_fold();
        });
    }

    /// Watches the device of the shown tab while its thread has it open, and nothing else.
    pub(super) fn watch_device(&mut self, tab: Option<DeviceTab>) {
        let thread = self.thread_id().map(str::to_owned);
        let wanted = tab.zip(thread).and_then(|(tab, thread)| {
            let service = self.devices.service.as_ref()?;
            service.session(&thread, &tab.target)?;
            let kind = service.host(&tab.target.host)?.kind;
            Some((thread, tab, kind))
        });
        let same = match (&self.device.live, &wanted) {
            (Some(live), Some((thread, tab, _))) => {
                live.thread == *thread && live.target == tab.target
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            return self.device_in_front();
        }
        if let Some(live) = self.device.live.take()
            && !self.watched_beside(live.number)
        {
            self.act(Action::Unwatch {
                number: live.number,
            });
        }
        if let Some((thread, tab, kind)) = wanted {
            if !self.join_watching(&thread, &tab.target) {
                self.start_watching(thread, &tab.target, tab.platform, kind);
            }
            self.device_in_front();
        }
    }

    /// Screenshots are asked for only while the window is in front.
    fn device_in_front(&mut self) {
        let away = self.threads.away;
        let Some(live) = self.device.live.as_mut().filter(|live| live.away != away) else {
            return;
        };
        live.away = away;
        let number = live.number;
        let message = if away { AWAY } else { BACK };
        self.act(Action::Tell {
            number,
            message: message.to_owned().into(),
        });
    }

    /// Whether another pane watches the stream of this number.
    fn watched_beside(&self, number: u64) -> bool {
        let same = |live: &Live| live.number == number;
        self.other_panes()
            .any(|pane| pane.device.live.as_ref().is_some_and(same))
    }

    /// Takes part in another pane's stream of this device, where there is one.
    pub(super) fn join_watching(&mut self, thread: &str, target: &Target) -> bool {
        let other = self.other_panes().find_map(|pane| {
            let live = pane.device.live.as_ref()?;
            (live.target == *target).then(|| Live {
                thread: thread.to_owned(),
                target: live.target.clone(),
                platform: live.platform,
                protocol: live.protocol,
                number: live.number,
                picture: live.picture.clone(),
                tap: live.tap.clone(),
                away: live.away,
                size: live.size,
                input: live.input,
                lost: live.lost.clone(),
                error: live.error.clone(),
                slow: live.slow.clone(),
                screen: live.screen,
                finger: None,
                last_home: None,
                saving: false,
            })
        });
        let joined = other.is_some();
        if joined {
            self.device.live = other;
        }
        joined
    }

    fn start_watching(
        &mut self,
        thread: String,
        target: &Target,
        platform: Platform,
        kind: HostKind,
    ) {
        self.devices.watches += 1;
        let number = WATCHES + self.devices.watches;
        let picture = Pixels::new();
        let tap = Tap::default();
        let paint = painter(picture.clone(), tap.clone());
        let draw = drawer(picture.clone(), tap.clone());
        let screen = Watched::of(target, platform, kind, paint, draw);
        let protocol = screen.protocol;
        self.act(Action::Screen { number, screen });
        self.device.live = Some(Live {
            thread,
            target: target.clone(),
            platform,
            protocol,
            number,
            picture,
            tap,
            away: false,
            size: None,
            input: false,
            lost: None,
            error: None,
            slow: None,
            screen: None,
            finger: None,
            last_home: None,
            saving: false,
        });
    }

    /// Watches the shown device anew, after its pictures failed: in every pane that shows it.
    pub fn reconnect_device(&mut self) {
        if let Some(live) = self.device.live.take() {
            let number = live.number;
            self.every_pane(|main| {
                main.device.live.take_if(|live| live.number == number);
            });
            self.act(Action::Unwatch { number });
        }
        self.sync_devices();
    }

    pub(super) fn device_seen(&mut self, number: u64, seen: &Seen) {
        let Some(live) = self.device.live.as_mut().filter(|one| one.number == number) else {
            return;
        };
        let thread = live.thread.clone();
        match seen {
            Seen::Size(width, height) => {
                live.size = Some((*width, *height));
                live.error = None;
                self.sync_device_fold();
            }
            Seen::Over { code, .. } if *code == REFUSED => {
                live.input = false;
                live.error = Some("The server does not let this app see the device.".to_owned());
            }
            Seen::Said(value) => match value["type"].as_str() {
                Some("input") => {
                    live.input = value["connected"] == true;
                    live.lost = value["detail"].as_str().map(str::to_owned);
                    if !live.input {
                        live.finger = None;
                    }
                }
                Some("screen") => {
                    live.screen = Config::read(value);
                    self.device_duo_screen();
                }
                Some("duo") => self.device_duo_answer(value),
                Some("video") => {
                    if let Some(slow) = value.get("slow") {
                        live.slow = slow.as_str().map(str::to_owned);
                    } else {
                        live.error = value["error"].as_str().map(str::to_owned);
                    }
                }
                // Only the pane that asked says how it went.
                Some("saved") if live.saving => {
                    live.saving = false;
                    match value["error"].as_str() {
                        Some(error) => {
                            let error = format!("Screenshot capture failed. {error}");
                            self.devices.errors.insert(thread, error);
                        }
                        None => {
                            self.devices.saved = value["file"].as_str().map(PathBuf::from);
                        }
                    }
                }
                _ => {}
            },
            Seen::Open | Seen::Lost | Seen::Over { .. } => {}
        }
    }

    fn devices_news(&mut self, news: talia_native_client::News) {
        use talia_native_client::News;
        match news {
            News::Again => {}
            News::Values(values) => {
                if let Some(service) = values.iter().rev().find_map(Service::read) {
                    self.devices_are(service);
                }
            }
            // The server failed it: the client asks again by itself, after longer and longer.
            News::Ended(Some(why)) if why.tag == talia_native_client::STALLED => {}
            // Refused: not followed again over this connection.
            News::Ended(why) => {
                self.ended_with(why.as_ref(), |main| main.devices.following = false)
            }
        }
    }

    /// A new snapshot: tabs for the devices that a thread has newly open, as an agent does.
    fn devices_are(&mut self, service: Service) {
        let known = |one: &devices::Opened| service.device(&one.target()).is_some();
        let now: HashSet<String> = (service.sessions.iter())
            .filter(|one| known(one))
            .map(session_key)
            .collect();
        // The first snapshot is what was there before this app looked.
        let before = self.devices.seen.replace(now);
        let mut new = Vec::new();
        if let Some(before) = before {
            for one in &service.sessions {
                let Some(device) = service.device(&one.target()) else {
                    continue;
                };
                let asked = Target {
                    host: one.host.clone(),
                    device: one.opened_as.clone().unwrap_or_else(|| one.device.clone()),
                };
                if !before.contains(&session_key(one))
                    && !self.devices.mine.contains(&(one.thread.clone(), asked))
                {
                    new.push((one.thread.clone(), DeviceTab::of(device)));
                }
            }
        }
        self.unfloat_ended(&service);
        self.devices.service = Some(service);
        for (thread, tab) in new {
            let surface = Surface::Device(Some(tab));
            // A tab that the user closed stays closed.
            if !self
                .devices
                .closed
                .contains(&(thread.clone(), surface.id()))
            {
                self.put_surface(&thread, &surface, &Surface::Device(None), false);
            }
        }
        self.sync_devices();
    }

    /// The last failure to show over the open thread's devices.
    #[must_use]
    pub fn device_error(&self) -> Option<&str> {
        self.devices
            .errors
            .get(self.thread_id()?)
            .map(String::as_str)
    }

    pub fn dismiss_device_error(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.devices.errors.remove(&thread);
        }
    }

    fn device_failed(&mut self, thread: &str, refusal: Refusal) {
        self.devices.errors.insert(thread.to_owned(), refusal.text);
    }

    /// Looks for devices again.
    pub fn refresh_devices(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.devices.checking = true;
        self.call(devices::list_again(), move |main, answer| {
            main.devices.checking = false;
            if let Err(refusal) = answer {
                main.device_failed(&thread, refusal);
            }
        });
    }

    /// Starts a host's tools again, after they failed.
    pub fn retry_device_host(&mut self, host: &str) {
        if self.devices.retrying.is_some() {
            return;
        }
        self.devices.retrying = Some(host.to_owned());
        let thread = self.thread_id().unwrap_or_default().to_owned();
        self.call(devices::retry(host), move |main, answer| {
            main.devices.retrying = None;
            if let Err(refusal) = answer {
                main.device_failed(&thread, refusal);
            }
        });
    }

    /// Opens a device of the list for the open thread, and shows it in its own tab.
    pub fn open_device(&mut self, target: &Target) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let device = self.devices.service.as_ref().and_then(|s| s.device(target));
        let Some(device) = device.cloned() else {
            return;
        };
        if self.devices.pending.is_some() {
            return;
        }
        self.devices.errors.remove(&thread);
        let tab = Surface::Device(Some(DeviceTab::of(&device))).id();
        self.devices.closed.remove(&(thread.clone(), tab));
        self.devices.pending = Some(Pending {
            thread: thread.clone(),
            device: device.clone(),
        });
        let asked = (thread.clone(), device.target());
        self.devices.mine.insert(asked.clone());
        // Closing the list's tab while the device starts keeps it closed.
        let picker = Surface::Device(None).id();
        self.call(devices::open(&thread, &device), move |main, answer| {
            main.devices.pending = None;
            main.devices.mine.remove(&asked);
            let value = match answer {
                Ok(value) => value,
                Err(refusal) => return main.device_failed(&thread, refusal),
            };
            let listed = main
                .surfaces_of(&thread)
                .iter()
                .any(|one| one.id() == picker);
            if !listed {
                return;
            }
            let opened = |key: &str, or: &str| {
                let got = value[key].as_str().filter(|got| !got.is_empty());
                got.unwrap_or(or).to_owned()
            };
            let tab = DeviceTab {
                target: Target {
                    host: opened("hostId", &device.host),
                    device: opened("deviceId", &device.id),
                },
                platform: device.platform,
                name: device.name.clone(),
            };
            if main.device().on(FLOAT_OVER) && main.thread_id() == Some(thread.as_str()) {
                main.float_device(tab);
                return;
            }
            let surface = Surface::Device(Some(tab));
            main.put_surface(&thread, &surface, &Surface::Device(None), true);
            main.sync_devices();
        });
    }

    /// Turns a device of the list off, which ends its sessions in every thread.
    pub fn stop_devices(&mut self, targets: &[Target]) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.devices.errors.remove(&thread);
        for target in targets {
            let service = self.devices.service.as_ref();
            let Some(device) = service.and_then(|s| s.device(target)).cloned() else {
                continue;
            };
            if !self.devices.stopping.insert(target.clone()) {
                continue;
            }
            let (thread, target) = (thread.clone(), target.clone());
            self.call(devices::shut_down(&device), move |main, answer| {
                main.devices.stopping.remove(&target);
                match answer {
                    Ok(_) => main.drop_device_tabs(&target),
                    Err(refusal) => main.device_failed(&thread, refusal),
                }
            });
        }
    }

    /// Turns the shown device off and closes its tab.
    pub fn power_off_device(&mut self) {
        let Some(live) = &self.device.live else {
            return;
        };
        let (thread, target) = (live.thread.clone(), live.target.clone());
        let id = self.surface().map(Surface::id);
        self.call(
            devices::close(&thread, &target, true),
            move |main, answer| match answer {
                Ok(_) => {
                    if let Some(id) = id {
                        main.drop_surface(&thread, &id);
                    }
                }
                Err(refusal) => main.device_failed(&thread, refusal),
            },
        );
    }

    /// Switches something in the setup.
    pub fn configure_devices(&mut self, what: Configure) {
        if self.devices.configuring.is_some() {
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.devices.errors.remove(&thread);
        self.devices.configuring = Some(what);
        self.call(devices::configure(what), move |main, answer| {
            main.devices.configuring = None;
            if let Err(refusal) = answer {
                main.device_failed(&thread, refusal);
            }
        });
    }

    pub(super) fn send_device(&mut self, messages: impl IntoIterator<Item = String>) {
        let Some(live) = self.device.live.as_ref().filter(|live| live.input) else {
            return;
        };
        let number = live.number;
        for message in messages {
            self.act(Action::Tell {
                number,
                message: message.into(),
            });
        }
    }

    /// A finger on the shown screen, at `x`, `y` from 0 to 1.
    pub fn device_touch(&mut self, phase: Touch, at: (f64, f64)) {
        let Some(live) = self.device.live.as_mut().filter(|live| live.input) else {
            return;
        };
        let at = (at.0.clamp(0.0, 1.0), at.1.clamp(0.0, 1.0));
        match phase {
            Touch::Begin => live.finger = Some(at),
            // Only a finger that is down moves or lifts.
            _ if live.finger.is_none() => return,
            Touch::Move if live.finger == Some(at) => return,
            Touch::Move => live.finger = Some(at),
            Touch::End => live.finger = None,
        }
        let message = input::touch(live.protocol, live.platform, live.screen, phase, at);
        self.send_device([message]);
    }

    pub fn device_button(&mut self, button: Button, now: Millis) {
        let Some(live) = self.device.live.as_mut() else {
            return;
        };
        let mut button = button;
        if button == Button::Home {
            let double = live.last_home.is_some_and(|at| now - at < DOUBLE_HOME);
            if double {
                button = Button::Recents;
            }
            live.last_home = (!double).then_some(now);
        }
        let message = input::button(live.protocol, live.platform, button);
        self.send_device(message);
    }

    /// A key for the device. False when it takes none now.
    pub fn device_key(&mut self, key: &Key, code: Option<&str>, held: Held) -> bool {
        let Some(live) = self.device.live.as_ref().filter(|live| live.input) else {
            return false;
        };
        let messages = input::key(live.protocol, key, code, held);
        let heard = !messages.is_empty();
        self.send_device(messages);
        heard
    }

    /// A key that types nothing by itself (`PhysicalInput` with no text).
    pub fn device_dead_key(&mut self, code: &str, held: Held) -> bool {
        let Some(live) = self.device.live.as_ref().filter(|live| live.input) else {
            return false;
        };
        let messages = input::dead_key(live.protocol, code, held);
        let heard = !messages.is_empty();
        self.send_device(messages);
        heard
    }

    /// The screen has or has lost the keyboard: what was being composed goes with it.
    pub fn device_focus(&mut self, typing: bool) {
        self.device.typing = typing;
        self.device.composing = None;
    }

    /// An input method's word, for the pane whose screen has the keyboard.
    pub fn device_composed(&mut self, ime: &Ime) -> bool {
        let mut heard = false;
        self.every_pane(|main| {
            if !main.device.typing {
                return;
            }
            heard = true;
            match ime {
                Ime::Preedit(words, ..) => {
                    main.device.composing = (!words.is_empty()).then(|| words.clone());
                }
                Ime::Commit(words) => {
                    main.device.composing = None;
                    main.device_paste(words);
                }
                _ => main.device.composing = None,
            }
        });
        heard
    }

    /// Pasted or composed text, which only an emulator takes.
    pub fn device_paste(&mut self, text: &str) {
        let Some(live) = self.device.live.as_ref() else {
            return;
        };
        let messages = input::text(live.protocol, text);
        self.send_device(messages);
    }

    /// Turns an iOS simulator a quarter further.
    pub fn rotate_device(&mut self) {
        let Some(live) = self.device.live.as_ref() else {
            return;
        };
        let message = input::rotate(live.screen);
        self.send_device([message]);
    }

    /// Saves a screenshot of the shown device where downloads go.
    pub fn save_device_screenshot(&mut self, now: Millis) {
        let Some(live) = &self.device.live else {
            return;
        };
        if live.saving || live.size.is_none() {
            return;
        }
        let service = self.devices.service.as_ref();
        let name = service.and_then(|service| service.device(&live.target));
        let name: String = name
            .map_or(live.target.device.as_str(), |device| device.name.as_str())
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let folder = self.devices.downloads.clone().or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME")?);
            let downloads = home.join("Downloads");
            Some(if downloads.is_dir() { downloads } else { home })
        });
        let Some(folder) = folder else { return };
        let file = folder.join(format!("{name}-{now}.png"));
        let number = live.number;
        if let Some(live) = &mut self.device.live {
            live.saving = true;
        }
        let message = format!("{SAVE}{}", file.display());
        self.devices.saved = None;
        self.dismiss_device_error();
        self.act(Action::Tell {
            number,
            message: message.into(),
        });
    }

    /// The tab of a device that was turned off goes, whichever thread it is of.
    fn drop_device_tabs(&mut self, target: &Target) {
        let of = |surface: &Surface| matches!(surface, Surface::Device(Some(tab)) if tab.target == *target);
        for (thread, id) in self.surfaces_where(of) {
            self.drop_surface(&thread, &id);
            // Not put away by the user: a later opening shows it again.
            self.devices.closed.remove(&(thread, id));
        }
        self.sync_devices();
    }

    /// The tab has gone: an opening by an agent does not bring it back.
    pub(super) fn closed_device_tab(&mut self, thread: &str, surface: &Surface) {
        if matches!(surface, Surface::Device(Some(_))) {
            let closed = (thread.to_owned(), surface.id());
            self.devices.closed.insert(closed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dots(size: (u32, u32)) -> Vec<u8> {
        (0..size.0 * size.1)
            .flat_map(|index| [u8::try_from(index).unwrap_or(0), 0, 0, 255])
            .collect()
    }

    #[test]
    fn a_picture_turns_clockwise() {
        // 0 1
        // 2 3
        // 4 5
        let red = |rgba: &[u8]| rgba.chunks(4).map(|p| p[0]).collect::<Vec<_>>();
        let turn = |by| {
            let (size, rgba) = turned((2, 3), dots((2, 3)), by);
            (size, red(&rgba))
        };
        assert_eq!(turn(0), ((2, 3), vec![0, 1, 2, 3, 4, 5]));
        assert_eq!(turn(90), ((3, 2), vec![4, 2, 0, 5, 3, 1]));
        assert_eq!(turn(180), ((2, 3), vec![5, 4, 3, 2, 1, 0]));
        assert_eq!(turn(270), ((3, 2), vec![1, 3, 5, 0, 2, 4]));
    }
}
