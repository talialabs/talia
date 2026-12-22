//! What the Device panel is told (`packages/contracts/src/device.ts`), with the
//! fields in the order upstream's schema writes them. A field that is
//! `Some(None)` is written as `null`: upstream's object holds the key with the
//! value `undefined`, which its codec writes so.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The id of this machine among the device hosts.
pub const LOCAL_HOST_ID: &str = "local";
pub const LOCAL_HOST_LABEL: &str = "This machine";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Availability {
    pub platform: Platform,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Availability {
    pub fn new(platform: Platform, reason: Option<String>) -> Self {
        Self {
            platform,
            available: reason.is_none(),
            reason,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolVersion {
    pub required_version: String,
    pub installed_versions: Vec<String>,
    pub running_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolVersions {
    pub hub: ToolVersion,
    pub agent: ToolVersion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostKind {
    Local,
    Ssh,
    Eas,
    Simlock,
}

/// One host of the list (`DeviceHostSummary`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSummary {
    pub id: String,
    pub label: String,
    pub platforms: Vec<Availability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolVersions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_inspection_error: Option<String>,
    pub hub_installed: bool,
    pub agent_device_installed: bool,
    pub kind: HostKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub host_id: String,
    pub id: String,
    pub platform: Platform,
    pub name: String,
    pub version: String,
    pub booted: bool,
    pub physical: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Booting {
    #[serde(flatten)]
    pub device: Device,
    pub thread_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub thread_id: String,
    pub host_id: String,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_as: Option<String>,
    pub platform: Platform,
    pub opened_at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Disabled,
    Idle,
    Installing,
    Starting,
    Ready,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android_discovery_incomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete_platforms: Option<Vec<Platform>>,
}

/// `hostStatuses`: in the order the hosts first had a status.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostStatuses(pub Vec<(String, HostStatus)>);

impl HostStatuses {
    pub fn get(&self, id: &str) -> Option<&HostStatus> {
        self.0
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, value)| value)
    }

    /// Replaces in place, as assigning a key of a JavaScript object does.
    pub fn set(&mut self, id: &str, status: HostStatus) {
        match self.0.iter_mut().find(|(key, _)| key == id) {
            Some(slot) => slot.1 = status,
            None => self.0.push((id.to_owned(), status)),
        }
    }

    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.0.retain(|(key, _)| keep(key));
    }
}

impl Serialize for HostStatuses {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(key, value)| (key, value)))
    }
}

/// `DeviceServiceState`, without the split of the hosts that the wire form has.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub supports_tool_update: bool,
    pub host_status: Status,
    pub host_status_detail: Option<Option<String>>,
    pub host_statuses: HostStatuses,
    pub devices: Vec<Device>,
    pub sessions: Vec<std::sync::Arc<Session>>,
    pub booting_devices: Option<Option<Vec<Booting>>>,
    pub onboarding_completed: bool,
    pub agent_access_enabled: bool,
    pub hub_base_path: &'static str,
    pub revision: i64,
    pub hosts: Vec<HostSummary>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Wire<'a> {
    supports_host_retry: bool,
    supports_tool_update: bool,
    supports_tool_inspection: bool,
    supports_eas_hosts: bool,
    supports_simlock_hosts: bool,
    host_status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_status_detail: &'a Option<Option<String>>,
    host_statuses: &'a HostStatuses,
    devices: &'a [Device],
    sessions: Vec<&'a Session>,
    #[serde(skip_serializing_if = "Option::is_none")]
    booting_devices: &'a Option<Option<Vec<Booting>>>,
    onboarding_completed: bool,
    agent_access_enabled: bool,
    hub_base_path: &'a str,
    revision: i64,
    hosts: Vec<&'a HostSummary>,
    eas_hosts: Vec<&'a HostSummary>,
    simlock_hosts: Vec<&'a HostSummary>,
}

impl State {
    fn hosts_of(&self, kinds: &[HostKind]) -> Vec<&HostSummary> {
        self.hosts
            .iter()
            .filter(|host| kinds.contains(&host.kind))
            .collect()
    }

    /// The state as clients decode it (`DeviceServiceStateWire`).
    pub fn wire(&self) -> Value {
        let wire = Wire {
            supports_host_retry: true,
            supports_tool_update: self.supports_tool_update,
            supports_tool_inspection: true,
            supports_eas_hosts: true,
            supports_simlock_hosts: true,
            host_status: self.host_status,
            host_status_detail: &self.host_status_detail,
            host_statuses: &self.host_statuses,
            devices: &self.devices,
            sessions: self.sessions.iter().map(AsRef::as_ref).collect(),
            booting_devices: &self.booting_devices,
            onboarding_completed: self.onboarding_completed,
            agent_access_enabled: self.agent_access_enabled,
            hub_base_path: self.hub_base_path,
            revision: self.revision,
            hosts: self.hosts_of(&[HostKind::Local, HostKind::Ssh]),
            eas_hosts: self.hosts_of(&[HostKind::Eas]),
            simlock_hosts: self.hosts_of(&[HostKind::Simlock]),
        };
        // Plain structs of strings, numbers and lists always serialize.
        serde_json::to_value(wire).unwrap_or(Value::Null)
    }
}
