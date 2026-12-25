//! The settings page Devices: the hosts that are reached over SSH, what is written of one, how a
//! source stands and which version a tool shows. The rules are the web app's own
//! (`components/settings/DeviceSourcesSettings.tsx` and beside it), held against it by
//! `tests/upstream/device_settings.mjs`.

use std::cmp::Ordering;

use serde_json::{Map, Value, json};

use crate::client::Call;
use crate::devices::{self, Availability, Configure, Platform, SLOW, Service, Status};
use crate::settings;

/// The setting with the hosts that are reached over SSH.
pub const HOSTS: &str = "deviceHosts";
/// Said of a host that was to be changed and is in no list.
pub const GONE: &str = "This device host no longer exists.";
const AMBIGUOUS: &str =
    "Multiple hosts match this SSH destination. Select the environment to edit its hosts.";

/// A host that the server reaches over SSH.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshHost {
    pub id: String,
    pub label: String,
    pub target: String,
    pub identity_file: Option<String>,
    pub port: Option<u16>,
}

impl SshHost {
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        Some(Self {
            id: text("id")?,
            label: text("label")?,
            target: text("target")?,
            identity_file: text("identityFile"),
            port: value["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok()),
        })
    }

    #[must_use]
    pub fn value(&self) -> Value {
        let mut value = Map::new();
        value.insert("kind".into(), "ssh".into());
        value.insert("id".into(), self.id.as_str().into());
        value.insert("label".into(), self.label.as_str().into());
        value.insert("target".into(), self.target.as_str().into());
        if let Some(file) = &self.identity_file {
            value.insert("identityFile".into(), file.as_str().into());
        }
        if let Some(port) = self.port {
            value.insert("port".into(), port.into());
        }
        value.into()
    }

    fn same_destination(&self, other: &Self) -> bool {
        self.target == other.target
            && self.port == other.port
            && self.identity_file == other.identity_file
    }

    /// Whether another server's host is this one: by its id, or by its name and destination
    /// (`deviceHostRemoved`).
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        self.id == other.id || (self.label == other.label && self.same_destination(other))
    }
}

/// The list of the settings, as it stands there.
#[must_use]
pub fn listed(settings: &Value) -> Vec<Value> {
    settings[HOSTS].as_array().cloned().unwrap_or_default()
}

/// What `String.prototype.trim` takes away.
fn trimmed(text: &str) -> &str {
    text.trim_matches(|one: char| one.is_whitespace() || one == '\u{feff}')
}

/// The host that was written, or none while the server would not take it. Without a name it is
/// called by its target, which is enough to try the connection but not to save it.
#[must_use]
pub fn written(id: &str, name: &str, target: &str, identity: &str, port: &str) -> Option<SshHost> {
    let target = trimmed(target);
    let spaced = target
        .chars()
        .any(|one| one.is_whitespace() || one == '\u{feff}');
    if target.is_empty() || target.starts_with('-') || spaced {
        return None;
    }
    let port = match port {
        "" => None,
        port if port.bytes().all(|byte| byte.is_ascii_digit()) => {
            Some(port.parse().ok().filter(|port: &u16| *port > 0)?)
        }
        _ => return None,
    };
    let name = trimmed(name);
    let identity = trimmed(identity);
    Some(SshHost {
        id: id.to_owned(),
        label: if name.is_empty() { target } else { name }.to_owned(),
        target: target.to_owned(),
        identity_file: (!identity.is_empty()).then(|| identity.to_owned()),
        port,
    })
}

/// The list with `host` saved or removed, everything else as it was (`updateDeviceHosts`).
///
/// # Errors
///
/// What keeps the list from being changed, in the web app's words.
pub fn changed(
    list: &[Value],
    host: &SshHost,
    remove: bool,
    edited: Option<&SshHost>,
) -> Result<Vec<Value>, &'static str> {
    let original = edited.unwrap_or(host);
    let read: Vec<Option<SshHost>> = list.iter().map(SshHost::read).collect();
    let by_destination = |of: &SshHost| {
        let mut matches = read
            .iter()
            .enumerate()
            .filter(|(_, one)| one.as_ref().is_some_and(|one| one.same_destination(of)));
        let first = matches.next().map(|(at, _)| at);
        match matches.next() {
            Some(_) => Err(AMBIGUOUS),
            None => Ok(first),
        }
    };
    let of_id = |id: &str| list.iter().position(|one| one["id"] == id);
    let by_id = of_id(&original.id);
    let moved = match by_id {
        Some(_) => None,
        None => by_destination(original)?,
    };
    let replaced = moved
        .and_then(|at| read[at].as_ref())
        .is_some_and(|one| one.label != original.label);
    if edited.is_some() && replaced {
        return Err(GONE);
    }
    let existing = match by_id.or(moved) {
        Some(at) => Some(at),
        None if remove => None,
        None => by_destination(host)?,
    };
    let mut next = list.to_vec();
    match existing {
        Some(at) if remove => {
            let id = next[at]["id"].clone();
            next.retain(|one| one["id"] != id);
        }
        Some(at) => {
            let mut saved = host.value();
            saved["id"] = next[at]["id"].clone();
            next[at] = saved;
        }
        None if remove => {}
        None => next.push(host.value()),
    }
    Ok(next)
}

/// Whether the host that is being edited is gone, so that saving would add it again
/// (`deviceHostRemoved`).
#[must_use]
pub fn removed(list: &[Value], original: &SshHost) -> bool {
    !list.iter().any(|one| {
        one["id"] == original.id.as_str()
            || SshHost::read(one)
                .is_some_and(|one| one.label == original.label && one.same_destination(original))
    })
}

#[must_use]
pub fn save(list: Vec<Value>) -> Call {
    Call::change("server.updateSettings", settings::patch(HOSTS, list.into()))
}

/// Has the server try the connection: it runs programs on that machine.
#[must_use]
pub fn test(host: &SshHost) -> Call {
    Call::change("device.testHost", host.value()).within(SLOW)
}

/// What a connection check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tested {
    /// The host is the server's own machine.
    Local,
    Connected(Vec<Availability>),
}

#[must_use]
pub fn tested(summary: &Value) -> Tested {
    if summary["kind"] == "local" {
        return Tested::Local;
    }
    let platforms = summary["platforms"].as_array().into_iter().flatten();
    Tested::Connected(
        platforms
            .filter_map(|one| {
                let platform = match one["platform"].as_str()? {
                    "ios" => Platform::Ios,
                    "android" => Platform::Android,
                    _ => return None,
                };
                Some(Availability {
                    platform,
                    available: one["available"] == true,
                    reason: one["reason"].as_str().map(str::to_owned),
                })
            })
            .collect(),
    )
}

/// A new host's id as the server takes it: the app's new id without its kind, whose colon the
/// contract refuses.
#[must_use]
pub fn host_id(new: &str) -> &str {
    new.rsplit_once(':').map_or(new, |(_, id)| id)
}

/// Turns the device hub on or off. Turned on from the page, devices also count as set up.
#[must_use]
pub fn use_devices(on: bool) -> Call {
    let mut call = devices::configure(Configure::Enabled(on));
    if on {
        call.payload["onboardingCompleted"] = true.into();
    }
    call
}

/// Looks for the devices again, once: a look reaches other machines, so it is not repeated by
/// itself after a broken connection.
#[must_use]
pub fn refresh() -> Call {
    Call::change("device.list", json!({})).within(SLOW)
}

/// Brings the hub (`"hub"`) or agent-device (`"agent"`) of the server's machine up to date.
#[must_use]
pub fn update_tool(tool: &str) -> Call {
    Call::change("device.list", json!({"updateTool": tool})).within(SLOW)
}

/// Looks which versions are installed.
#[must_use]
pub fn inspect() -> Call {
    Call::read("device.list", json!({"inspectOnly": true})).within(SLOW)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Pending,
    Warning,
    Error,
}

/// What a source's row says about it when something is not as it should be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub tone: Tone,
    pub label: &'static str,
    pub detail: Option<String>,
}

/// How a host stands (`hostStatus`); none where there is nothing to say.
#[must_use]
pub fn standing(service: Option<&Service>, host: &str) -> Option<Standing> {
    let said = |tone, label, detail: &Option<String>| {
        Some(Standing {
            tone,
            label,
            detail: detail.clone(),
        })
    };
    let Some(service) = service else {
        return said(Tone::Pending, "Loading", &None);
    };
    let state = service.host_states.get(host)?;
    match state.status {
        Status::Ready => {
            let label = match state.incomplete.as_slice() {
                [] => return None,
                [Platform::Ios] => "iOS list may be incomplete",
                [Platform::Android] => "Android list may be incomplete",
                _ => "Device list may be incomplete",
            };
            said(Tone::Warning, label, &state.detail)
        }
        Status::Installing | Status::Starting => said(Tone::Pending, "Starting", &state.detail),
        Status::Failed => said(Tone::Error, "Failed", &state.detail),
        Status::Disabled | Status::Idle => None,
    }
}

/// `localeCompare` of two versions with `numeric`: runs of digits by their value.
fn by_number(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let digits = |text: &str| {
            text.find(|one: char| !one.is_ascii_digit())
                .unwrap_or(text.len())
        };
        let (x, y) = (digits(a), digits(b));
        if x > 0 && y > 0 {
            let value = |text: &str| text.trim_start_matches('0').to_owned();
            let (m, n) = (value(&a[..x]), value(&b[..y]));
            let order = m.len().cmp(&n.len()).then_with(|| m.cmp(&n));
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (&a[x..], &b[y..]);
            continue;
        }
        let (mut first, mut second) = (a.chars(), b.chars());
        match (first.next(), second.next()) {
            (Some(m), Some(n)) if m == n => (a, b) = (first.as_str(), second.as_str()),
            (m, n) => return m.cmp(&n),
        }
    }
}

/// The version a tool's row names: the running one, else the required one where it is installed,
/// else the highest installed (`DeviceToolVersions`).
#[must_use]
pub fn shown_version(tool: &Value) -> Option<&str> {
    if let Some(running) = tool["runningVersion"].as_str() {
        return Some(running);
    }
    let installed = || {
        let all = tool["installedVersions"].as_array().into_iter().flatten();
        all.filter_map(Value::as_str)
    };
    installed()
        .find(|one| tool["requiredVersion"] == *one)
        .or_else(|| installed().max_by(|a, b| by_number(a, b)))
}

/// Whether the version the server needs is not installed.
#[must_use]
pub fn outdated(tool: &Value) -> bool {
    let Some(required) = tool["requiredVersion"].as_str() else {
        return false;
    };
    let installed = tool["installedVersions"].as_array().into_iter().flatten();
    !installed.into_iter().any(|one| one == required)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web() -> Value {
        serde_json::from_str(include_str!(
            "../tests/upstream/expected/device-settings.json"
        ))
        .expect("the recorded answers")
    }

    fn each<'a>(recorded: &'a Value, key: &str) -> &'a [Value] {
        recorded[key].as_array().expect(key)
    }

    fn host(value: &Value) -> SshHost {
        SshHost::read(value).expect("a host")
    }

    #[test]
    fn the_list_changes_as_the_web_app_changes_it() {
        let web = web();
        for one in each(&web, "updates") {
            let list = one["list"].as_array().expect("a list");
            let edited = SshHost::read(&one["edited"]);
            let found = changed(
                list,
                &host(&one["host"]),
                one["remove"] == true,
                edited.as_ref(),
            );
            match found {
                Ok(next) => assert_eq!(Value::from(next), one["result"], "{one}"),
                Err(words) => assert_eq!(words, one["error"], "{one}"),
            }
        }
        for one in each(&web, "removed") {
            let list = one["list"].as_array().expect("a list");
            let found = removed(list, &host(&one["original"]));
            assert_eq!(one["removed"], found, "{one}");
        }
    }

    #[test]
    fn what_is_written_is_sent_as_the_web_app_sends_it() {
        let web = web();
        for one in each(&web, "parsed") {
            let text = |at: usize| one["written"][at].as_str().expect("a field");
            let found = written("a", text(0), text(1), text(2), text(3));
            let found = found.map_or(Value::Null, |host| host.value());
            assert_eq!(found, one["sent"], "{one}");
        }
    }

    #[test]
    fn a_source_stands_and_a_tool_is_named_as_in_the_web_app() {
        let web = web();
        for one in each(&web, "statuses") {
            let service = (!one["status"].is_null()).then(|| {
                let mut service = Service::default();
                if one["status"]["status"].is_string() {
                    let snapshot = json!({
                        "hostStatus": "ready", "hostStatuses": {"one": one["status"]},
                    });
                    service = Service::read(&snapshot).expect("a snapshot");
                }
                service
            });
            let found = standing(service.as_ref(), "one").map(|standing| {
                let tone = match standing.tone {
                    Tone::Pending => "pending",
                    Tone::Warning => "warning",
                    Tone::Error => "error",
                };
                json!([tone, standing.label, standing.detail])
            });
            assert_eq!(found.unwrap_or(Value::Null), one["shown"], "{one}");
        }
        for one in each(&web, "shown") {
            let found = shown_version(&one["tool"]).map_or(Value::Null, Value::from);
            assert_eq!(found, one["shown"], "{one}");
        }
    }

    /// The pattern of a device host's id in the contract: `^[a-zA-Z0-9][a-zA-Z0-9_-]*$`.
    fn taken_by_the_server(id: &str) -> bool {
        id.starts_with(|one: char| one.is_ascii_alphanumeric())
            && id
                .chars()
                .all(|one| one.is_ascii_alphanumeric() || one == '_' || one == '-')
    }

    #[test]
    fn a_new_host_has_an_id_the_server_takes() {
        let live = crate::new_id("host");
        assert!(!taken_by_the_server(&live), "{live}");
        assert!(taken_by_the_server(host_id(&live)), "{live}");
        assert_eq!(host_id(&live).len(), 32);
        assert_eq!(host_id("host-1"), "host-1");
    }

    #[test]
    fn devices_turned_on_here_count_as_set_up_and_a_look_is_not_repeated() {
        assert_eq!(
            use_devices(true).payload,
            json!({"enabled": true, "onboardingCompleted": true})
        );
        assert_eq!(
            use_devices(false).payload,
            json!({"enabled": false, "agentAccessEnabled": false})
        );
        assert_ne!(refresh(), crate::devices::list_again());
    }
}
