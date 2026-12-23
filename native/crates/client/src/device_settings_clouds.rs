//! Expo (EAS) and Simlock hosts on the settings page Devices: what the settings hold of them, what
//! is sent to save one, and the two checks of a key.
//!
//! A key is a `SettingsSecretValue`: nothing, a typed text, or a reference into a secret provider.
//! The server sends a saved text as a marker; sending the marker back keeps the key. Every call
//! that may carry a key is marked private.

use serde_json::{Map, Value, json};

use crate::client::Call;
use crate::devices::SLOW;
use crate::settings;

pub const EAS: &str = "easDeviceHosts";
pub const SIMLOCK: &str = "simlockDeviceHosts";
/// The setting that offers Simlock pools.
pub const SIMLOCK_ON: &str = "simlockDeviceHostsEnabled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Eas,
    Simlock,
}

/// A number of a host, within its range.
#[derive(Debug)]
pub struct Limit {
    pub key: &'static str,
    pub label: &'static str,
    pub min: u32,
    pub max: u32,
    pub usual: u32,
}

const fn limit(key: &'static str, label: &'static str, min: u32, max: u32, usual: u32) -> Limit {
    Limit {
        key,
        label,
        min,
        max,
        usual,
    }
}

const EAS_LIMITS: [Limit; 3] = [
    limit("maxConcurrentSessions", "Sessions at once", 1, 20, 2),
    limit("maxSessionMinutes", "Session minutes", 1, 115, 30),
    limit("idleMinutes", "Idle minutes", 1, 60, 10),
];
const SIMLOCK_LIMITS: [Limit; 2] = [
    limit("maxLeases", "Devices at once", 1, 20, 2),
    limit("maxLeaseMinutes", "Lease minutes", 5, 240, 60),
];

impl Kind {
    /// The list of the settings that holds these hosts.
    #[must_use]
    pub fn setting(self) -> &'static str {
        match self {
            Self::Eas => EAS,
            Self::Simlock => SIMLOCK,
        }
    }

    /// The field of a host that holds its key.
    #[must_use]
    pub fn key_field(self) -> &'static str {
        match self {
            Self::Eas => "accessToken",
            Self::Simlock => "agentToken",
        }
    }

    #[must_use]
    pub fn limits(self) -> &'static [Limit] {
        match self {
            Self::Eas => &EAS_LIMITS,
            Self::Simlock => &SIMLOCK_LIMITS,
        }
    }

    /// The name a new host starts with.
    #[must_use]
    pub fn new_label(self) -> &'static str {
        match self {
            Self::Eas => "Expo Simulators",
            Self::Simlock => "Simlock",
        }
    }
}

/// The hosts of one kind, as the settings hold them.
#[must_use]
pub fn listed(settings: &Value, kind: Kind) -> Vec<Value> {
    let list = settings[kind.setting()].as_array();
    list.cloned().unwrap_or_default()
}

/// The number a host holds, or the usual one.
#[must_use]
pub fn number(host: &Value, limit: &Limit) -> u32 {
    let held = host[limit.key]
        .as_u64()
        .and_then(|one| u32::try_from(one).ok());
    held.unwrap_or(limit.usual)
}

/// Whether a host has a key: a saved one or a reference.
#[must_use]
pub fn has_key(key: &Value) -> bool {
    key.as_str().is_some_and(|text| !text.is_empty()) || key.is_object()
}

/// What the form of a host says.
pub struct Draft<'a> {
    pub id: &'a str,
    pub label: &'a str,
    /// The Expo project; none for the one of the thread's project.
    pub app: Option<&'a str>,
    /// The gateway of a Simlock pool.
    pub url: &'a str,
    pub key: Value,
    /// In the order of [`Kind::limits`].
    pub numbers: Vec<&'a str>,
}

/// Whether `url` is an origin the server takes: `^https?://[^\s/]+/?$`.
#[must_use]
pub fn is_origin(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
    else {
        return false;
    };
    let host = rest.strip_suffix('/').unwrap_or(rest);
    !host.is_empty() && !host.chars().any(|one| one == '/' || one.is_whitespace())
}

/// Whether two written addresses of a gateway are one to the server: it compares them as `URL`
/// writes them, without a trailing slash.
#[must_use]
pub fn same_gateway(one: &str, other: &str) -> bool {
    fn written(url: &str) -> String {
        let url = url.trim().to_lowercase();
        let url = url.strip_suffix('/').unwrap_or(&url);
        let port = if url.starts_with("https:") {
            ":443"
        } else {
            ":80"
        };
        url.strip_suffix(port).unwrap_or(url).to_owned()
    }
    written(one) == written(other)
}

/// Whether `words` say `secret` again: whole, escaped as JSON writes it, or eight characters in a
/// row of it, as a shortened repeat does.
#[must_use]
pub fn repeats(words: &str, secret: &str) -> bool {
    let escaped = Value::from(secret).to_string();
    let escaped = escaped.trim_matches('"');
    if words.contains(secret) || words.contains(escaped) {
        return true;
    }
    let letters: Vec<char> = secret.chars().collect();
    letters
        .windows(8)
        .any(|part| words.contains(&part.iter().collect::<String>()))
}

/// The host that the form says, or why it cannot be saved.
pub fn written(kind: Kind, draft: &Draft<'_>) -> Result<Value, &'static str> {
    let label = draft.label.trim();
    if label.is_empty() {
        return Err("Give the host a label.");
    }
    let mut host = Map::new();
    host.insert(
        "kind".into(),
        match kind {
            Kind::Eas => "eas".into(),
            Kind::Simlock => "simlock".into(),
        },
    );
    host.insert("id".into(), draft.id.into());
    host.insert("label".into(), label.into());
    if kind == Kind::Simlock {
        let url = draft.url.trim();
        if !is_origin(url) {
            return Err("Enter the gateway's origin, such as https://gateway.example.ts.net:4700.");
        }
        host.insert("gatewayUrl".into(), url.into());
    } else if let Some(app) = draft.app.map(str::trim).filter(|app| !app.is_empty()) {
        host.insert("appId".into(), app.into());
    }
    host.insert(kind.key_field().into(), draft.key.clone());
    for (limit, typed) in kind.limits().iter().zip(&draft.numbers) {
        let number = typed.trim().parse::<u32>().ok();
        let number = number.filter(|one| (limit.min..=limit.max).contains(one));
        let number = number.ok_or("Keep the limits within the ranges shown.")?;
        host.insert(limit.key.into(), number.into());
    }
    let host = Value::Object(host);
    if kind == Kind::Eas && host["idleMinutes"].as_u64() >= host["maxSessionMinutes"].as_u64() {
        return Err("Idle minutes must be smaller than session minutes.");
    }
    Ok(host)
}

/// `list` with `host` in the place of the one with its id, or at the end. With `keep_key` the host
/// keeps the key the list holds for it.
#[must_use]
pub fn changed(list: &[Value], kind: Kind, host: &Value, keep_key: bool) -> Vec<Value> {
    let field = kind.key_field();
    let same = |one: &Value| one["id"] == host["id"];
    let mut next = host.clone();
    if keep_key {
        let held = list
            .iter()
            .find(|one| same(one))
            .map(|one| one[field].clone());
        next[field] = held.filter(has_key).unwrap_or_else(|| "".into());
    }
    let mut list = list.to_vec();
    match list.iter_mut().find(|one| same(one)) {
        Some(one) => *one = next,
        None => list.push(next),
    }
    list
}

#[must_use]
pub fn removed(list: &[Value], id: &str) -> Vec<Value> {
    let kept = list.iter().filter(|one| one["id"] != id);
    kept.cloned().collect()
}

#[must_use]
pub fn save(kind: Kind, list: Vec<Value>) -> Call {
    let patch = settings::patch(kind.setting(), list.into());
    Call::change("server.updateSettings", patch).private()
}

/// Asks who the Expo key signs in as. `key` is none for the saved one of `host`.
#[must_use]
pub fn account(host: Option<&str>, key: Option<&Value>) -> Call {
    let mut input = Map::new();
    if let Some(host) = host {
        input.insert("hostId".into(), host.into());
    }
    if let Some(key) = key {
        input.insert("accessToken".into(), key.clone());
    }
    Call::change("device.easAccount", input.into())
        .private()
        .within(SLOW)
}

/// Asks a Simlock gateway whom a key stands for. Without a key and a host it is the key of the
/// server's own machine.
#[must_use]
pub fn identity(url: &str, host: Option<&str>, key: Option<&Value>) -> Call {
    let mut input = json!({ "gatewayUrl": url });
    if let Some(key) = key {
        input["agentToken"] = key.clone();
    } else if let Some(host) = host {
        input["hostId"] = host.into();
    }
    Call::change("device.simlockIdentity", input)
        .private()
        .within(SLOW)
}

/// An Expo account a key signed in to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub words: String,
    /// The projects: id and full name.
    pub apps: Vec<(String, String)>,
}

#[must_use]
pub fn signed_in(answer: &Value) -> Account {
    let who = answer["signedInAs"].as_str().unwrap_or_default();
    let words = match answer["credentialSource"].as_str() {
        Some("env") => format!("Signed in as {who} with EXPO_TOKEN on the server."),
        Some("eas-login") => format!("Signed in as {who} with the server's eas login."),
        _ => format!("Signed in as {who} with the access token saved here."),
    };
    let apps = answer["apps"].as_array().into_iter().flatten();
    let apps = apps.filter_map(|one| {
        let id = one["id"].as_str()?.to_owned();
        Some((id, one["fullName"].as_str()?.to_owned()))
    });
    Account {
        words,
        apps: apps.collect(),
    }
}

#[must_use]
pub fn accepted(answer: &Value) -> String {
    let who = answer["signedInAs"].as_str().unwrap_or_default();
    if answer["tokenSource"] == "env" {
        format!("Using this machine's agent-device token ({who}).")
    } else {
        format!("Accepted as {who}.")
    }
}

/// What the limits of a saved host allow, as its row says it.
#[must_use]
pub fn limits_words(kind: Kind, host: &Value) -> String {
    let numbers: Vec<u32> = kind.limits().iter().map(|one| number(host, one)).collect();
    let plural = |count: u32| if count == 1 { "" } else { "s" };
    match (kind, numbers.as_slice()) {
        (Kind::Eas, [sessions, minutes, idle]) => format!(
            "Up to {sessions} session{} at once, each stopped after {minutes} min or {idle} idle min",
            plural(*sessions)
        ),
        (Kind::Simlock, [leases, minutes]) => format!(
            "Up to {leases} device{} at once, each released after {minutes} min",
            plural(*leases)
        ),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web(key: &str) -> Vec<Value> {
        let recorded: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/device-settings.json"
        ))
        .expect("the recorded answers");
        recorded[key].as_array().expect(key).clone()
    }

    #[test]
    fn the_lists_change_as_the_web_app_changes_them() {
        for one in web("cloud") {
            let list = one["list"].as_array().expect("a list");
            let found = if one["remove"] == true {
                removed(list, one["host"]["id"].as_str().expect("an id"))
            } else {
                changed(list, Kind::Eas, &one["host"], one["keep"] == true)
            };
            assert_eq!(Value::from(found), one["result"], "{one}");
        }
    }

    #[test]
    fn the_limits_and_the_origins_are_the_web_apps() {
        for one in web("limits") {
            let kind = if one["kind"] == "eas" {
                Kind::Eas
            } else {
                Kind::Simlock
            };
            assert_eq!(one["words"], limits_words(kind, &one["host"]));
        }
        for one in web("origins") {
            let url = one["url"].as_str().expect("a url");
            assert_eq!(one["taken"], is_origin(url), "{url}");
        }
    }

    #[test]
    fn a_gateway_is_the_same_as_the_server_compares_it() {
        for one in web("gateways") {
            let (left, right) = (one["one"].as_str(), one["other"].as_str());
            let found = same_gateway(left.expect("a url"), right.expect("a url"));
            assert_eq!(one["same"], found, "{one}");
        }
    }

    #[test]
    fn a_shortened_or_escaped_repeat_of_a_key_is_seen() {
        let key = "made\\up-key-7301";
        assert!(repeats("no: made\\up-key-7301", key));
        assert!(repeats(r#"no: "made\\up-key-7301""#, key));
        assert!(repeats("no: made\\up-...", key));
        assert!(!repeats("no such key", key));
        assert!(repeats("no abc", "abc"));
    }

    #[test]
    fn a_host_is_refused_for_what_the_server_would_refuse() {
        let draft = |url, numbers: &[&'static str]| Draft {
            id: "one",
            label: " Pool ",
            app: Some(" "),
            url,
            key: "".into(),
            numbers: numbers.to_vec(),
        };
        let pool = draft("https://gateway.test", &["2", "60"]);
        let host = written(Kind::Simlock, &pool).expect("a pool");
        assert_eq!(host["label"], "Pool");
        for numbers in [["0", "60"], ["21", "60"], ["2", "4"], ["2", "x"]] {
            assert!(written(Kind::Simlock, &draft("https://g.test", &numbers)).is_err());
        }
        let expo = written(Kind::Eas, &draft("", &["2", "30", "10"])).expect("a host");
        assert!(expo.get("appId").is_none() && expo.get("gatewayUrl").is_none());
        assert!(written(Kind::Eas, &draft("", &["2", "30", "30"])).is_err());
    }
}
