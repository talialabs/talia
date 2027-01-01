//! Devices in the panel: the requests, and what their answers mean (`packages/contracts`'
//! `device.ts` and the web app's `components/device`). The screen and its input are in [`screen`].

mod avcc;
pub mod duo;
pub mod fold;
pub mod hub;
pub mod input;
pub mod screen;
pub mod tools;
mod video;
pub mod words;

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::client::{Call, Follow};
use crate::own_words;

/// The id of the server's own machine.
pub const LOCAL_HOST: &str = "local";
/// Starting a device, or installing the tools on the way, takes minutes.
pub(crate) const SLOW: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    fn read(value: &Value) -> Option<Self> {
        match value.as_str() {
            Some("ios") => Some(Self::Ios),
            Some("android") => Some(Self::Android),
            _ => None,
        }
    }

    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ios => "iOS",
            Self::Android => "Android",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub host: String,
    pub id: String,
    pub platform: Platform,
    pub name: String,
    pub version: String,
    pub booted: bool,
    /// A phone, not a simulator or emulator.
    pub physical: bool,
}

impl Device {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            host: text(value, "hostId")?,
            id: text(value, "id")?,
            platform: Platform::read(&value["platform"])?,
            name: text(value, "name")?,
            version: text(value, "version").unwrap_or_default(),
            booted: value["booted"] == true,
            physical: value["physical"] == true,
        })
    }

    #[must_use]
    pub fn target(&self) -> Target {
        Target {
            host: self.host.clone(),
            device: self.id.clone(),
        }
    }
}

/// Which device of which machine.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: String,
    pub device: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKind {
    Local,
    Ssh,
    /// Expo's cloud simulators.
    Eas,
    /// A Simlock pool.
    Simlock,
}

impl HostKind {
    /// Settings and rotating an emulator run commands on the device's own machine, which Expo and
    /// Simlock do not let in.
    #[must_use]
    pub fn runs_commands(self) -> bool {
        matches!(self, Self::Local | Self::Ssh)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Availability {
    pub platform: Platform,
    pub available: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    pub id: String,
    pub label: String,
    pub kind: HostKind,
    pub platforms: Vec<Availability>,
    pub agent_tools: bool,
    /// Which versions of the tools it has (`DeviceToolVersions`); null where nobody looked.
    pub versions: Value,
}

impl Host {
    fn read(value: &Value) -> Option<Self> {
        let kind = match value["kind"].as_str()? {
            "local" => HostKind::Local,
            "ssh" => HostKind::Ssh,
            "eas" => HostKind::Eas,
            "simlock" => HostKind::Simlock,
            _ => return None,
        };
        Some(Self {
            id: text(value, "id")?,
            label: text(value, "label")?,
            kind,
            platforms: list(&value["platforms"], |platform| {
                Some(Availability {
                    platform: Platform::read(&platform["platform"])?,
                    available: platform["available"] == true,
                    reason: own(platform, "reason"),
                })
            }),
            agent_tools: value["agentDeviceInstalled"] == true,
            versions: value["tools"].clone(),
        })
    }
}

/// How far a host's device support is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    Disabled,
    #[default]
    Idle,
    Installing,
    Starting,
    Ready,
    Failed,
}

impl Status {
    fn read(value: &Value) -> Self {
        match value.as_str() {
            Some("disabled") => Self::Disabled,
            Some("installing") => Self::Installing,
            Some("starting") => Self::Starting,
            Some("ready") => Self::Ready,
            Some("failed") => Self::Failed,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostState {
    pub status: Status,
    pub detail: Option<String>,
    /// Lists that may miss devices.
    pub incomplete: Vec<Platform>,
}

/// A device opened for a thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub thread: String,
    pub host: String,
    pub device: String,
    /// The id it was opened by, when booting gave it another.
    pub opened_as: Option<String>,
    pub at: String,
}

impl Opened {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            thread: text(value, "threadId")?,
            host: text(value, "hostId")?,
            device: text(value, "deviceId")?,
            opened_as: text(value, "openedAs"),
            at: text(value, "openedAt").unwrap_or_default(),
        })
    }

    #[must_use]
    pub fn target(&self) -> Target {
        Target {
            host: self.host.clone(),
            device: self.device.clone(),
        }
    }
}

/// Everything the server says about devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Service {
    /// Of the server's own machine.
    pub status: Status,
    pub detail: Option<String>,
    pub host_states: HashMap<String, HostState>,
    pub hosts: Vec<Host>,
    pub devices: Vec<Device>,
    pub sessions: Vec<Opened>,
    /// Devices that are starting, with the thread that asked.
    pub booting: Vec<(String, Device)>,
    pub onboarded: bool,
    pub agent_access: bool,
    pub offers: Offers,
}

/// What this server can be asked to do beyond showing devices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offers {
    pub host_retry: bool,
    pub tool_update: bool,
    pub tool_inspection: bool,
    pub eas_hosts: bool,
    pub simlock_hosts: bool,
}

impl Service {
    /// A snapshot of `subscribeDeviceState`. What is of an unknown kind is left out.
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        value["hostStatus"].as_str()?;
        let host_states = value["hostStatuses"].as_object().into_iter().flatten();
        let hosts = ["hosts", "easHosts", "simlockHosts"]
            .iter()
            .flat_map(|key| list(&value[*key], Host::read))
            .collect();
        Some(Self {
            status: Status::read(&value["hostStatus"]),
            detail: own(value, "hostStatusDetail"),
            host_states: host_states
                .map(|(id, state)| {
                    let mut incomplete = list(&state["incompletePlatforms"], Platform::read);
                    if state["androidDiscoveryIncomplete"] == true
                        && !incomplete.contains(&Platform::Android)
                    {
                        incomplete.push(Platform::Android);
                    }
                    let state = HostState {
                        status: Status::read(&state["status"]),
                        detail: own(state, "detail"),
                        incomplete,
                    };
                    (id.clone(), state)
                })
                .collect(),
            hosts,
            devices: list(&value["devices"], Device::read),
            sessions: list(&value["sessions"], Opened::read),
            booting: list(&value["bootingDevices"], |device| {
                Some((text(device, "threadId")?, Device::read(device)?))
            }),
            onboarded: value["onboardingCompleted"] == true,
            agent_access: value["agentAccessEnabled"] == true,
            offers: Offers {
                host_retry: value["supportsHostRetry"] == true,
                tool_update: value["supportsToolUpdate"] == true,
                tool_inspection: value["supportsToolInspection"] == true,
                eas_hosts: value["supportsEasHosts"] == true,
                simlock_hosts: value["supportsSimlockHosts"] == true,
            },
        })
    }

    #[must_use]
    pub fn device(&self, target: &Target) -> Option<&Device> {
        self.devices
            .iter()
            .find(|device| device.host == target.host && device.id == target.device)
    }

    #[must_use]
    pub fn host(&self, id: &str) -> Option<&Host> {
        self.hosts.iter().find(|host| host.id == id)
    }

    /// The session of a thread that has this device open.
    #[must_use]
    pub fn session(&self, thread: &str, target: &Target) -> Option<&Opened> {
        self.sessions.iter().find(|session| {
            session.thread == thread
                && session.host == target.host
                && session.device == target.device
        })
    }

    /// Whether some host can show devices, and whether one is on its way there
    /// (`deviceHubReadiness`).
    #[must_use]
    pub fn readiness(&self) -> (bool, bool) {
        let all = || {
            let own = std::iter::once(self.status);
            own.chain(self.host_states.values().map(|host| host.status))
        };
        let ready = all().any(|status| status == Status::Ready);
        let busy =
            !ready && all().any(|status| matches!(status, Status::Installing | Status::Starting));
        (ready, busy)
    }

    /// The host whose devices are listed, when this one was chosen.
    #[must_use]
    pub fn shown_host(&self, chosen: Option<&str>) -> Option<&Host> {
        chosen
            .and_then(|id| self.host(id))
            .or_else(|| {
                self.hosts.iter().find(|host| {
                    let state = self.host_states.get(&host.id);
                    state.is_some_and(|state| state.status == Status::Ready)
                })
            })
            .or_else(|| self.hosts.first())
    }

    /// The devices of a host by platform, the running ones first (`groupDevices`).
    #[must_use]
    pub fn groups(&self, host: Option<&str>) -> Vec<(Platform, Vec<&Device>)> {
        [Platform::Ios, Platform::Android]
            .into_iter()
            .filter_map(|platform| {
                let mut devices: Vec<&Device> = { self.devices.iter() }
                    .filter(|device| {
                        device.platform == platform && host.is_none_or(|host| device.host == host)
                    })
                    .collect();
                devices.sort_by(|one, other| {
                    other.booted.cmp(&one.booted).then_with(|| {
                        let lower = |device: &Device| device.name.to_lowercase();
                        lower(one).cmp(&lower(other))
                    })
                });
                (!devices.is_empty()).then_some((platform, devices))
            })
            .collect()
    }
}

/// The state of all devices, whole each time.
#[must_use]
pub fn follow_state() -> Follow {
    Follow::retrying("subscribeDeviceState", json!({}))
}

/// Looks for devices again.
#[must_use]
pub fn list_again() -> Call {
    Call::read("device.list", json!({})).within(SLOW)
}

/// The same, after the host's tools failed to start (`DeviceHostUpdates`, `supportsHostRetry`).
#[must_use]
pub fn retry(host: &str) -> Call {
    Call::change("device.list", json!({"retryHostId": host})).within(SLOW)
}

/// What the setup steps switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Configure {
    /// Switching it off takes the agents' access along.
    Enabled(bool),
    AgentAccess(bool),
    Done,
}

#[must_use]
pub fn configure(what: Configure) -> Call {
    let payload = match what {
        Configure::Enabled(true) => json!({"enabled": true}),
        Configure::Enabled(false) => json!({"enabled": false, "agentAccessEnabled": false}),
        Configure::AgentAccess(on) => json!({"agentAccessEnabled": on}),
        Configure::Done => json!({"onboardingCompleted": true}),
    };
    Call::change("device.configure", payload).within(SLOW)
}

/// Opens a device for a thread, starting it when it is not running.
#[must_use]
pub fn open(thread: &str, device: &Device) -> Call {
    let payload = json!({
        "threadId": thread, "hostId": device.host, "deviceId": device.id,
        "platform": device.platform.wire(),
    });
    Call::change("device.open", payload).within(SLOW)
}

/// Ends the thread's session, and with `shutdown` the device too.
#[must_use]
pub fn close(thread: &str, target: &Target, shutdown: bool) -> Call {
    let mut payload = Map::new();
    payload.insert("threadId".into(), thread.into());
    payload.insert("hostId".into(), target.host.as_str().into());
    payload.insert("deviceId".into(), target.device.as_str().into());
    payload.insert("shutdown".into(), shutdown.into());
    Call::change("device.close", payload.into())
}

#[must_use]
pub fn shut_down(device: &Device) -> Call {
    let payload = json!({
        "hostId": device.host, "deviceId": device.id, "platform": device.platform.wire(),
    });
    Call::change("device.shutdown", payload)
}

/// `encodeURIComponent`.
#[must_use]
pub fn component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn text(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

/// The server's own words.
fn own(value: &Value, key: &str) -> Option<String> {
    let text = value[key].as_str()?;
    Some(own_words::said(text).into_owned())
}

fn list<T>(value: &Value, read: impl Fn(&Value) -> Option<T>) -> Vec<T> {
    let items = value.as_array().into_iter().flatten();
    items.filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Value {
        let device = |id: &str, platform: &str, name: &str, booted: bool| {
            json!({"hostId": "local", "id": id, "platform": platform, "name": name,
                   "version": "1", "booted": booted, "physical": false})
        };
        let mut booting = device("tablet", "android", "Tablet", false);
        booting["threadId"] = "one".into();
        json!({
            "hostStatus": "ready",
            "hostStatuses": {"local": {"status": "ready", "androidDiscoveryIncomplete": true}},
            "hosts": [{"id": "local", "label": "This machine", "kind": "local",
                       "platforms": [{"platform": "ios", "available": false,
                                      "reason": "No Xcode."}],
                       "hubInstalled": true, "agentDeviceInstalled": false}],
            "easHosts": [{"id": "cloud", "label": "Expo", "kind": "eas", "platforms": []}],
            "devices": [
                device("b", "android", "beta", false),
                device("a", "android", "Alpha", false),
                device("z", "android", "Zulu", true),
                device("i", "ios", "Phone", false),
                {"id": "unreadable"},
            ],
            "sessions": [{"threadId": "one", "hostId": "local", "deviceId": "z",
                          "openedAs": "Zulu", "platform": "android", "openedAt": "now"}],
            "bootingDevices": [booting],
            "onboardingCompleted": true,
            "agentAccessEnabled": false,
            "hubBasePath": "/api/device-hub",
            "revision": 3,
        })
    }

    #[test]
    fn a_snapshot_is_read_grouped_and_sorted() {
        let service = Service::read(&snapshot()).expect("a snapshot");
        let kinds: Vec<_> = service.hosts.iter().map(|host| host.kind).collect();
        assert_eq!(kinds, [HostKind::Local, HostKind::Eas]);
        assert_eq!(service.readiness(), (true, false));
        let groups: Vec<_> = (service.groups(Some("local")).into_iter())
            .map(|(platform, devices)| {
                let names = devices.iter().map(|device| device.name.clone());
                (platform, names.collect::<Vec<_>>())
            })
            .collect();
        let names = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            groups,
            [
                (Platform::Ios, names(&["Phone"])),
                (Platform::Android, names(&["Zulu", "Alpha", "beta"])),
            ]
        );
        assert_eq!(
            service.shown_host(None).map(|host| host.id.as_str()),
            Some("local")
        );
        let target = Target {
            host: "local".into(),
            device: "z".into(),
        };
        assert!(service.session("one", &target).is_some());
        assert!(service.session("two", &target).is_none());
        assert_eq!(service.host_states["local"].incomplete, [Platform::Android]);
        assert_eq!(service.booting[0].0, "one");
    }

    #[test]
    fn an_opening_host_counts_while_none_is_ready() {
        let mut service = Service::read(&snapshot()).expect("a snapshot");
        service.status = Status::Starting;
        service.host_states.clear();
        assert_eq!(service.readiness(), (false, true));
    }

    #[test]
    fn the_calls_name_the_device_as_the_server_reads_it() {
        let service = Service::read(&snapshot()).expect("a snapshot");
        let device = &service.devices[0];
        let call = open("one", device);
        assert_eq!(call.method, "device.open");
        assert_eq!(
            call.payload,
            json!({"threadId": "one", "hostId": "local", "deviceId": "b", "platform": "android"})
        );
        assert_eq!(
            configure(Configure::Enabled(false)).payload,
            json!({"enabled": false, "agentAccessEnabled": false})
        );
    }
}
