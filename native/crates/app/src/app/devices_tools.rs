//! The tools of the shown device: what it says of itself, and what is changed on it.
//!
//! As the web app's `useDeviceControls`: the device is read when its tab is shown, one thing is done
//! to a device at a time, and each answer is what the device says afterwards.

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Refusal;
use talia_native_client::browser::stream::Seen;
use talia_native_client::client::{Action as Ask, Call, NOT_REACHED};
use talia_native_client::devices::hub::{self, Element, Entry};
use talia_native_client::devices::tools::{self, Action, Decision, Detail};
use talia_native_client::devices::{Platform, Target};

use super::Main;
use super::notices::Notice;

/// The numbers of what is followed on a device hub start here, apart from the screens'.
pub const HUB: u64 = 1 << 48;

/// What is followed, by its place in [`Shown::follows`].
const FRONT: usize = 0;
const LOG: usize = 1;
const FRAMES: usize = 2;

/// What is shown of one device.
#[derive(Default)]
pub struct Reading {
    pub detail: Option<Detail>,
    pub error: Option<String>,
    /// The number of the newest read; an older one's answer is out of date.
    number: u64,
}

/// A field that sends what is typed into it, and is emptied once that is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Url,
    Launch,
    Push,
}

/// Which of the tools' menus and selects is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Turn,
    RailSize,
    Size,
    Orientation,
    Preset,
    Permission,
    Filter,
}

/// What a pane's tools are, beside its device.
pub struct Shown {
    /// The device whose tools are looked at.
    pub target: Option<Target>,
    pub reading: Reading,
    /// The panel of tools is open.
    pub panel: bool,
    pub menu: Option<Open>,
    /// The width of the room the panel has beside or over the device.
    pub width: f32,
    pub app: TextEdit,
    pub permission: &'static str,
    pub latitude: TextEdit,
    pub longitude: TextEdit,
    pub url: TextEdit,
    pub launch: TextEdit,
    pub push: TextEdit,
    follows: [Option<(u64, hub::Follow)>; 3],
    /// The app in front as the hub's stream says, once it has.
    front: Option<Option<String>>,
    /// The event log is unfolded.
    pub log_open: bool,
    pub log: Vec<Entry>,
    /// The frames of the elements are drawn over the screen.
    pub overlay: bool,
    pub elements: Vec<Element>,
}

impl Default for Shown {
    fn default() -> Self {
        Self {
            target: None,
            reading: Reading::default(),
            panel: false,
            menu: None,
            width: 0.0,
            app: TextEdit::new(""),
            permission: "camera",
            latitude: TextEdit::new(""),
            longitude: TextEdit::new(""),
            url: TextEdit::new(""),
            launch: TextEdit::new(""),
            push: TextEdit::new(""),
            follows: [None, None, None],
            front: None,
            log_open: false,
            log: Vec::new(),
            overlay: false,
            elements: Vec::new(),
        }
    }
}

/// What holds for a device in whichever pane shows it.
#[derive(Default)]
pub struct State {
    reads: u64,
    pub(super) follows: u64,
    /// Devices something is being done to.
    busy: HashSet<Target>,
    /// Why the last thing done to a device did not work.
    errors: HashMap<Target, String>,
}

impl Main {
    /// Reads the device that has come into view; its tools start afresh.
    pub(super) fn sync_device_tools(&mut self) {
        let service = self.devices.service.as_ref();
        let live = self.device.live.as_ref().map(|live| &live.target);
        let wanted = live.filter(|target| {
            let host = service.and_then(|service| service.host(&target.host));
            host.is_some_and(|host| host.kind.runs_commands())
        });
        if self.device.tools.target.as_ref() == wanted {
            return self.follow_device_hub();
        }
        let wanted = wanted.cloned();
        for slot in 0..self.device.tools.follows.len() {
            self.unfollow_hub(slot);
        }
        self.device.tools = Shown {
            target: wanted.clone(),
            width: self.device.tools.width,
            ..Shown::default()
        };
        if let Some(target) = wanted {
            self.read_device(target);
        }
        self.follow_device_hub();
    }

    /// Follows on the hub what is looked at now, and nothing else.
    fn follow_device_hub(&mut self) {
        let tools = &self.device.tools;
        let platform = self.device.live.as_ref().map(|live| live.platform);
        let wanted = match tools.target.as_ref().zip(platform) {
            Some((target, platform)) => {
                let ios = platform == Platform::Ios;
                [
                    ios.then(|| hub::front(target)),
                    (ios && tools.panel && tools.log_open).then(|| hub::log(target)),
                    tools.overlay.then(|| hub::elements_of(target, platform)),
                ]
            }
            None => [None, None, None],
        };
        for (slot, wanted) in wanted.into_iter().enumerate() {
            let now = self.device.tools.follows[slot].as_ref().map(|one| &one.1);
            if now == wanted.as_ref() {
                continue;
            }
            self.unfollow_hub(slot);
            if let Some(follow) = wanted {
                self.devices_tools.follows += 1;
                let number = HUB + self.devices_tools.follows;
                self.device.tools.follows[slot] = Some((number, follow.clone()));
                self.act(Ask::DeviceHub { number, follow });
            }
        }
    }

    /// Gives one up, with what it has brought.
    fn unfollow_hub(&mut self, slot: usize) {
        let Some((number, _)) = self.device.tools.follows[slot].take() else {
            return;
        };
        match slot {
            FRONT => self.device.tools.front = None,
            LOG => self.device.tools.log.clear(),
            _ => self.device.tools.elements.clear(),
        }
        self.act(Ask::Unwatch { number });
    }

    pub(super) fn device_hub_seen(&mut self, number: u64, seen: &Seen) {
        if self.device_fold_seen(number, seen) {
            return;
        }
        let platform = self.device.live.as_ref().map(|live| live.platform);
        let tools = &mut self.device.tools;
        let slot =
            (tools.follows.iter()).position(|one| one.as_ref().is_some_and(|one| one.0 == number));
        let (Some(slot), Seen::Said(value), Some(platform)) = (slot, seen, platform) else {
            return;
        };
        match slot {
            FRONT => {
                if let Some(app) = hub::front_app(value) {
                    tools.front = Some(app);
                }
            }
            LOG => hub::append(&mut tools.log, value),
            FRAMES => tools.elements = hub::elements(platform, value),
            _ => {}
        }
    }

    pub fn toggle_device_panel(&mut self) {
        self.device.tools.menu = None;
        self.device.tools.panel = !self.device.tools.panel;
        self.follow_device_hub();
    }

    pub fn toggle_device_log(&mut self) {
        self.device.tools.log_open = !self.device.tools.log_open;
        self.follow_device_hub();
    }

    pub fn toggle_device_overlay(&mut self) {
        self.device.tools.overlay = !self.device.tools.overlay;
        self.follow_device_hub();
    }

    fn read_device(&mut self, target: Target) {
        self.devices_tools.reads += 1;
        let number = self.devices_tools.reads;
        self.device.tools.reading.number = number;
        self.call(tools::detail(&target), move |main, answer| {
            let reading = &mut main.device.tools.reading;
            // Another device is looked at, or something has been done to this one since.
            if reading.number != number {
                return;
            }
            match answer {
                Ok(value) => match Detail::read(&value) {
                    Some(detail) => reading.detail = Some(detail),
                    None => reading.error = Some("The device's answer cannot be read.".to_owned()),
                },
                Err(refusal) => reading.error = Some(refusal.text),
            }
        });
    }

    /// Why the shown device could not be read, or what was last done to it failed.
    #[must_use]
    pub fn device_tools_error(&self) -> Option<&str> {
        let tools = &self.device.tools;
        let target = tools.target.as_ref()?;
        let done = self.devices_tools.errors.get(target).map(String::as_str);
        done.or(tools.reading.error.as_deref())
    }

    /// Something is being done to the shown device.
    #[must_use]
    pub fn device_tools_pending(&self) -> bool {
        let target = self.device.tools.target.as_ref();
        target.is_some_and(|target| self.devices_tools.busy.contains(target))
    }

    /// Nothing can be changed now.
    #[must_use]
    pub fn device_tools_disabled(&self) -> bool {
        self.device.tools.reading.detail.is_none() || self.device_tools_pending()
    }

    /// The app in front of the shown device.
    #[must_use]
    pub fn device_front_app(&self) -> Option<&str> {
        match &self.device.tools.front {
            Some(app) => app.as_deref(),
            None => self.device.tools.reading.detail.as_ref()?.app.as_deref(),
        }
    }

    /// Does one thing to the shown device.
    pub fn device_act(&mut self, action: Action) {
        self.device_do(action, None);
    }

    /// What is typed into a field, when it says something.
    #[must_use]
    pub fn device_line(&self, line: Line) -> Option<&str> {
        let tools = &self.device.tools;
        let edit = match line {
            Line::Url => &tools.url,
            Line::Launch => &tools.launch,
            Line::Push => &tools.push,
        };
        Some(tools::trimmed(&edit.text)).filter(|words| !words.is_empty())
    }

    /// Sends what is typed into a field.
    pub fn device_send(&mut self, line: Line) {
        let Some(words) = self.device_line(line).map(str::to_owned) else {
            return;
        };
        let action = match line {
            Line::Url => Action::OpenUrl(words),
            Line::Launch => Action::Launch(words),
            Line::Push => match self.device_front_app() {
                Some(app) => Action::Push {
                    app: app.to_owned(),
                    alert: words,
                },
                None => return,
            },
        };
        self.device_do(action, Some(line));
    }

    fn device_do(&mut self, action: Action, sent: Option<Line>) {
        let Some(target) = self.device.tools.target.clone() else {
            return;
        };
        if self.device_tools_disabled() {
            return;
        }
        self.devices_tools.busy.insert(target.clone());
        self.devices_tools.errors.remove(&target);
        self.device.tools.reading.error = None;
        let call: Call = tools::action(&target, &action);
        self.call(call, move |main, answer| {
            main.devices_tools.busy.remove(&target);
            let shown = main.device.tools.target.as_ref() == Some(&target);
            match answer {
                Ok(value) => main.device_done(&target, &value, sent.filter(|_| shown)),
                Err(refusal) => main.device_act_failed(target, refusal, shown),
            }
        });
    }

    /// What the device says after something was done to it, to every pane that shows it.
    fn device_done(&mut self, target: &Target, value: &Value, sent: Option<Line>) {
        match sent {
            Some(Line::Url) => self.device.tools.url = TextEdit::new(""),
            Some(Line::Launch) => self.device.tools.launch = TextEdit::new(""),
            Some(Line::Push) => self.device.tools.push = TextEdit::new(""),
            None => {}
        }
        let Some(detail) = Detail::read(value) else {
            return;
        };
        self.every_pane(|main| {
            if main.device.tools.target.as_ref() == Some(target) {
                // What a read still on its way says is older than this.
                main.devices_tools.reads += 1;
                main.device.tools.reading.number = main.devices_tools.reads;
                main.device.tools.reading.detail = Some(detail.clone());
            }
        });
    }

    fn device_act_failed(&mut self, target: Target, refusal: Refusal, shown: bool) {
        // Without an answer it may well have been done.
        let lost = refusal.tag == NOT_REACHED && !refusal.never_sent();
        let words = if lost {
            "No answer came; it may have been done.".to_owned()
        } else {
            refusal.text
        };
        if shown {
            self.devices_tools.errors.insert(target.clone(), words);
            if lost {
                self.read_device(target);
            }
        } else {
            // Said where the person is now.
            let name = self
                .devices
                .service
                .as_ref()
                .and_then(|s| s.device(&target));
            let name = name.map_or(target.device.clone(), |device| device.name.clone());
            self.notify(Notice::error(format!("{name}: {words}")));
        }
    }

    /// Grants, takes back or forgets a right of the app typed, or else of the app in front.
    pub fn device_right(&mut self, decision: Decision) {
        let Some(app) = self.device_right_app() else {
            return;
        };
        let permission = self.device.tools.permission;
        self.device_act(Action::Permission {
            app,
            permission,
            decision,
        });
    }

    /// The app a right would be decided for.
    #[must_use]
    pub fn device_right_app(&self) -> Option<String> {
        let tools = &self.device.tools;
        let typed = tools.app.text.trim();
        let app = if typed.is_empty() {
            self.device_front_app()?.to_owned()
        } else {
            typed.to_owned()
        };
        Some(app)
    }

    /// Stands the device at the place typed.
    pub fn device_locate(&mut self) {
        let tools = &self.device.tools;
        if let Some((latitude, longitude)) =
            tools::location(&tools.latitude.text, &tools.longitude.text)
        {
            self.device_act(Action::Location {
                latitude,
                longitude,
            });
        }
    }

    /// Fills in a known place and stands the device there.
    pub fn device_preset(&mut self, name: &str) {
        let Some((_, latitude, longitude)) = tools::PRESETS.iter().find(|one| one.0 == name) else {
            return;
        };
        if self.device_tools_disabled() {
            return;
        }
        self.device.tools.latitude = TextEdit::new(latitude.to_string());
        self.device.tools.longitude = TextEdit::new(longitude.to_string());
        self.device_locate();
    }

    pub fn device_forget_location(&mut self, platform: Platform) {
        if platform != Platform::Ios || self.device_tools_disabled() {
            return;
        }
        self.device.tools.latitude = TextEdit::new("");
        self.device.tools.longitude = TextEdit::new("");
        self.device_act(Action::ClearLocation);
    }
}
