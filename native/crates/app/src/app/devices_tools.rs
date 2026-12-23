//! The tools of the shown device: what it says of itself, and what is changed on it.
//!
//! As the web app's `useDeviceControls`: the device is read when its tab is shown, one thing is done
//! to a device at a time, and each answer is what the device says afterwards.

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use talia_native_client::Refusal;
use talia_native_client::client::{Call, NOT_REACHED};
use talia_native_client::devices::tools::{self, Action, Decision, Detail};
use talia_native_client::devices::{Platform, Target};

use super::Main;
use super::notices::Notice;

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

pub struct State {
    /// The device whose tools are looked at.
    pub shown: Option<Target>,
    pub reading: Reading,
    reads: u64,
    /// Devices something is being done to.
    busy: HashSet<Target>,
    /// Why the last thing done to a device did not work.
    errors: HashMap<Target, String>,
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
}

impl Default for State {
    fn default() -> Self {
        Self {
            shown: None,
            reading: Reading::default(),
            reads: 0,
            busy: HashSet::new(),
            errors: HashMap::new(),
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
        }
    }
}

impl Main {
    /// Reads the device that has come into view; its tools start afresh.
    pub(super) fn sync_device_tools(&mut self) {
        let service = self.devices.service.as_ref();
        let wanted = self
            .devices
            .live
            .as_ref()
            .map(|live| &live.target)
            .filter(|target| {
                let host = service.and_then(|service| service.host(&target.host));
                host.is_some_and(|host| host.kind.runs_commands())
            });
        if self.devices_tools.shown.as_ref() == wanted {
            return;
        }
        let wanted = wanted.cloned();
        let tools = &mut self.devices_tools;
        tools.shown.clone_from(&wanted);
        tools.reading = Reading::default();
        tools.panel = false;
        tools.menu = None;
        tools.app = TextEdit::new("");
        tools.permission = "camera";
        tools.latitude = TextEdit::new("");
        tools.longitude = TextEdit::new("");
        tools.url = TextEdit::new("");
        tools.launch = TextEdit::new("");
        tools.push = TextEdit::new("");
        if let Some(target) = wanted {
            self.read_device(target);
        }
    }

    fn read_device(&mut self, target: Target) {
        self.devices_tools.reads += 1;
        let number = self.devices_tools.reads;
        self.devices_tools.reading.number = number;
        self.call(tools::detail(&target), move |main, answer| {
            let reading = &mut main.devices_tools.reading;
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
        let tools = &self.devices_tools;
        let target = tools.shown.as_ref()?;
        let done = tools.errors.get(target).map(String::as_str);
        done.or(tools.reading.error.as_deref())
    }

    /// Something is being done to the shown device.
    #[must_use]
    pub fn device_tools_pending(&self) -> bool {
        let tools = &self.devices_tools;
        (tools.shown.as_ref()).is_some_and(|target| tools.busy.contains(target))
    }

    /// Nothing can be changed now.
    #[must_use]
    pub fn device_tools_disabled(&self) -> bool {
        self.devices_tools.reading.detail.is_none() || self.device_tools_pending()
    }

    /// The app in front of the shown device.
    #[must_use]
    pub fn device_front_app(&self) -> Option<&str> {
        self.devices_tools.reading.detail.as_ref()?.app.as_deref()
    }

    /// Does one thing to the shown device.
    pub fn device_act(&mut self, action: Action) {
        self.device_do(action, None);
    }

    /// What is typed into a field, when it says something.
    #[must_use]
    pub fn device_line(&self, line: Line) -> Option<&str> {
        let tools = &self.devices_tools;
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
        let Some(target) = self.devices_tools.shown.clone() else {
            return;
        };
        if self.device_tools_disabled() {
            return;
        }
        self.devices_tools.busy.insert(target.clone());
        self.devices_tools.errors.remove(&target);
        self.devices_tools.reading.error = None;
        let call: Call = tools::action(&target, &action);
        self.call(call, move |main, answer| {
            main.devices_tools.busy.remove(&target);
            let shown = main.devices_tools.shown.as_ref() == Some(&target);
            match answer {
                Ok(value) => {
                    if shown && let Some(detail) = Detail::read(&value) {
                        // What a read still on its way says is older than this.
                        main.devices_tools.reads += 1;
                        main.devices_tools.reading.number = main.devices_tools.reads;
                        main.devices_tools.reading.detail = Some(detail);
                    }
                    let tools = &mut main.devices_tools;
                    match sent.filter(|_| shown) {
                        Some(Line::Url) => tools.url = TextEdit::new(""),
                        Some(Line::Launch) => tools.launch = TextEdit::new(""),
                        Some(Line::Push) => tools.push = TextEdit::new(""),
                        None => {}
                    }
                }
                Err(refusal) => main.device_act_failed(target, refusal, shown),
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
        let permission = self.devices_tools.permission;
        self.device_act(Action::Permission {
            app,
            permission,
            decision,
        });
    }

    /// The app a right would be decided for.
    #[must_use]
    pub fn device_right_app(&self) -> Option<String> {
        let tools = &self.devices_tools;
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
        let tools = &self.devices_tools;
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
        self.devices_tools.latitude = TextEdit::new(latitude.to_string());
        self.devices_tools.longitude = TextEdit::new(longitude.to_string());
        self.device_locate();
    }

    pub fn device_forget_location(&mut self, platform: Platform) {
        if platform != Platform::Ios || self.device_tools_disabled() {
            return;
        }
        self.devices_tools.latitude = TextEdit::new("");
        self.devices_tools.longitude = TextEdit::new("");
        self.device_act(Action::ClearLocation);
    }
}
