//! Devices that come in through Talia Connect: those that wait to be let in, those that a server
//! trusts, and which of them this app has not told of yet.
//!
//! As the web app's `connectDeviceNotices.ts` and `ConnectionsSettings.logic.ts`. A device says
//! itself what it is called, so nothing here is more than what it claims; its code is made from its
//! key by the server, and a request is of one key for as long as it is there.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::time::{self, Millis};
use crate::{access, handoff};

/// Under which the web app keeps up to when each server's devices were seen, by the environment.
pub const SEEN_THROUGH: &str = "t3code:connect-devices-seen-through";
/// The server's setting: a new device waits until somebody lets it in.
pub const REQUIRE_APPROVAL: &str = "requireConnectDeviceApproval";
/// The subject of a session that came in this way.
pub(crate) const SUBJECT: &str = "cloud-connect";
/// The longest word a device may say of itself, so that the code beside it stays in sight.
const LONGEST: usize = 80;
/// The most marks on one letter: a pile of them is drawn over the line above, where a code stands.
const MARKS: usize = 3;

/// What a device says of itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Client {
    label: Option<String>,
    os: Option<String>,
    browser: Option<String>,
    address: Option<String>,
}

impl Client {
    fn read(value: &Value) -> Self {
        let words = |key: &str| claimed(value[key].as_str()?);
        Self {
            label: words("label"),
            os: words("os"),
            browser: words("browser"),
            address: words("ipAddress"),
        }
    }

    /// `connectDeviceName`.
    #[must_use]
    pub fn name(&self) -> &str {
        { self.label.as_deref() }
            .or(self.os.as_deref())
            .or(self.browser.as_deref())
            .unwrap_or("this device")
    }

    /// `describeConnectDeviceClient`.
    #[must_use]
    pub fn line(&self) -> String {
        let mut bits: Vec<&str> = Vec::new();
        for bit in [&self.label, &self.os, &self.browser, &self.address] {
            if let Some(bit) = bit
                && !bits.contains(&bit.as_str())
            {
                bits.push(bit);
            }
        }
        if bits.is_empty() {
            "Unknown device".to_owned()
        } else {
            bits.join(" \u{b7} ")
        }
    }
}

/// What is not seen, or turns the direction of what follows: with it a name could look empty, or
/// change how the code beside it reads. The last two are drawn blank but are no spaces.
static HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
    let hidden = r"[\p{Cf}\p{Default_Ignorable_Code_Point}\x{2800}\x{1d159}]";
    Regex::new(hidden).expect("a fixed pattern")
});
/// Marks beyond those a letter may have, and all where there is no letter before them.
static PILED: LazyLock<Regex> = LazyLock::new(|| {
    let piled = format!(r"(^|\s)\p{{M}}+|(\p{{M}}{{{MARKS}}})\p{{M}}+");
    Regex::new(&piled).expect("a fixed pattern")
});

/// What a person can see of a name, on one line.
fn visible(said: &str) -> String {
    // Lines and tabs are spaces, as a browser draws them.
    let said: String = { said.chars() }
        .map(|one| if one.is_control() { ' ' } else { one })
        .collect();
    let said = HIDDEN.replace_all(&said, "");
    let said = PILED.replace_all(&said, "$1$2");
    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What somebody says of themselves, so that it cannot hide or turn what stands beside it. None
/// when nothing of it can be seen.
pub(crate) fn claimed(said: &str) -> Option<String> {
    let shown = visible(said);
    let cut: String = shown.chars().take(LONGEST).collect();
    let cut = if cut.len() < shown.len() {
        format!("{cut}\u{2026}")
    } else {
        cut
    };
    (!cut.is_empty()).then_some(cut)
}

/// A device that waits to be let in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The pairing link that is approved or revoked. The server binds it to one key.
    pub id: String,
    /// What the device shows too.
    pub code: String,
    pub client: Client,
    pub created: Millis,
    pub expires: Millis,
}

impl Request {
    /// Of a pairing link that has a request in it. One without a code cannot be compared with
    /// anything, so it is not offered.
    pub(crate) fn read(link: &Value) -> Option<Self> {
        let request = &link["connectDeviceRequest"];
        Some(Self {
            id: said(link, "id")?,
            code: said(request, "verificationCode")?,
            client: Client::read(&request["client"]),
            created: moment(link, "createdAt").unwrap_or_default(),
            expires: moment(link, "expiresAt")?,
        })
    }
}

/// A device the server trusts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trusted {
    /// The thumbprint of its key.
    pub key: String,
    pub code: String,
    pub client: Client,
    pub approved: Millis,
}

impl Trusted {
    pub(crate) fn read(value: &Value) -> Option<Self> {
        Some(Self {
            key: said(value, "proofKeyThumbprint")?,
            code: said(value, "verificationCode").unwrap_or_default(),
            client: Client::read(&value["client"]),
            approved: moment(value, "approvedAt")?,
        })
    }
}

fn said(value: &Value, key: &str) -> Option<String> {
    let text = value[key].as_str().filter(|text| !text.is_empty());
    text.map(str::to_owned)
}

fn moment(value: &Value, key: &str) -> Option<Millis> {
    value[key].as_str().and_then(time::millis)
}

/// The devices of one server that came after `seen`, and up to when they are seen after that
/// (`unseenConnectDevices`). An app that never looked starts from the newest one, so that it does
/// not announce itself.
#[must_use]
pub fn unseen(devices: &[Trusted], seen: Option<Millis>) -> (Vec<Trusted>, Millis) {
    let newest = { devices.iter() }.map(|one| one.approved).max();
    let newest = newest.unwrap_or_default().max(0);
    let Some(seen) = seen else {
        return (Vec::new(), newest);
    };
    let new = devices.iter().filter(|one| one.approved > seen);
    (new.cloned().collect(), newest.max(seen))
}

/// The devices one notice names, for all servers together (`mergeUnseenConnectDevices`): a device
/// has one key on every server, so it counts once. Its address is left out where servers disagree.
#[must_use]
pub fn merged<'a>(unseen: impl IntoIterator<Item = &'a Trusted>) -> Vec<(String, Client)> {
    let mut all: Vec<(String, Client)> = Vec::new();
    for one in unseen {
        match all.iter_mut().find(|(key, _)| *key == one.key) {
            None => all.push((one.key.clone(), one.client.clone())),
            Some((_, known)) => {
                if known.address != one.client.address {
                    known.address = None;
                }
            }
        }
    }
    all
}

/// Whether this session may see who has access and change it (`AuthAccessWriteScope`): only then is
/// it asked about new devices.
#[must_use]
pub fn may_manage(session: &Value) -> bool {
    { [access::READ, access::WRITE].iter() }.all(|scope| handoff::holds(session, scope))
}

/// Up to when each server's devices were seen, as it is kept.
#[must_use]
pub fn seen_through(kept: &Value) -> HashMap<String, Millis> {
    let kept = kept.as_object().into_iter().flatten();
    kept.filter_map(|(server, at)| Some((server.clone(), at.as_f64()?)))
        .map(|(server, at)| {
            #[expect(clippy::cast_possible_truncation, reason = "a time in milliseconds")]
            let at = at as Millis;
            (server, at)
        })
        .collect()
}

/// The same with these servers seen further: never less far than another app has kept meanwhile.
#[must_use]
pub fn with_seen(kept: Value, seen: &[(String, Millis)]) -> Value {
    let before = seen_through(&kept);
    let mut kept = match kept {
        Value::Object(kept) => kept,
        _ => serde_json::Map::new(),
    };
    for (server, at) in seen {
        let at = before.get(server).copied().unwrap_or_default().max(*at);
        kept.insert(server.clone(), json!(at));
    }
    Value::Object(kept)
}

/// The title of the notice about a device that came in without being asked about.
#[must_use]
pub fn signed_in_title(servers: &[&str]) -> String {
    match servers {
        [one] => format!("New device signed in to {one}"),
        many => format!("New device signed in to {} environments", many.len()),
    }
}

/// What it says.
#[must_use]
pub fn signed_in_words(devices: &[(String, Client)]) -> String {
    match devices {
        [(_, client)] => format!(
            "{} connected through Talia Connect. Not you? Review it.",
            client.line()
        ),
        many => format!(
            "{} devices connected through Talia Connect. Not you? Review them.",
            many.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upstream() -> Value {
        let words = include_str!("../tests/upstream/expected/connect_devices.json");
        serde_json::from_str(words).expect("the recorded answers")
    }

    fn list(value: &Value) -> Vec<Trusted> {
        let all = value.as_array().expect("a list").iter();
        all.map(|one| Trusted::read(one).expect("a device"))
            .collect()
    }

    fn all(value: &Value) -> &[Value] {
        value.as_array().expect("a list")
    }

    #[test]
    fn a_device_is_called_as_the_web_app_calls_it() {
        for case in all(&upstream()["names"]) {
            let client = Client::read(&case["client"]);
            assert_eq!(case["name"], client.name(), "{case}");
            assert_eq!(case["line"], client.line(), "{case}");
        }
    }

    #[test]
    fn the_devices_not_told_of_are_the_web_app_s() {
        for case in all(&upstream()["unseen"]) {
            let (new, newest) = unseen(&list(&case["devices"]), case["seen"].as_i64());
            let keys: Vec<_> = new.into_iter().map(|one| one.key).collect();
            assert_eq!(case["unseen"], json!(keys), "{case}");
            assert_eq!(case["newest"], newest, "{case}");
        }
    }

    #[test]
    fn one_notice_names_a_device_once() {
        for case in all(&upstream()["merged"]) {
            let hosts: Vec<_> = all(&case["hosts"]).iter().map(list).collect();
            let named = merged(hosts.iter().flatten());
            let named: Vec<_> = { named.iter() }
                .map(|(key, client)| json!([key, client.line()]))
                .collect();
            assert_eq!(case["devices"], json!(named), "{case}");
        }
    }

    #[test]
    fn what_was_seen_never_goes_back() {
        let kept = json!({"desk": 20, "tower": 5});
        let seen = [("desk".to_owned(), 10), ("den".to_owned(), 7)];
        let kept = with_seen(kept, &seen);
        assert_eq!(kept, json!({"desk": 20, "tower": 5, "den": 7}));
        assert_eq!(with_seen(Value::Null, &seen)["den"], 7);
    }

    #[test]
    fn a_name_cannot_hide_or_turn_the_code_beside_it() {
        let client = Client::read(&json!({"label": "Pho\u{202e}ne\n\u{200b}", "os": "\u{2066}"}));
        assert_eq!(client.line(), "Phone");
        // Of blank letters and tags alone nothing is left, so it is called by what it runs.
        for unseen in [
            "\u{61c}",
            "\u{ad}",
            "\u{180e}",
            "\u{3164}",
            "\u{ffa0}",
            "\u{115f}",
            "\u{2800}",
            "\u{e0041}",
            "\u{fe0f}",
            "\u{301}",
            "\u{3000}",
            "\u{85}",
        ] {
            let client = Client::read(&json!({"label": unseen.repeat(3), "os": "iOS"}));
            assert_eq!(client.name(), "iOS", "{}", unseen.escape_unicode());
            assert_eq!(client.line(), "iOS", "{}", unseen.escape_unicode());
            let client = Client::read(&json!({"label": unseen}));
            assert_eq!(client.line(), "Unknown device");
        }
        // Accents stay, a pile of them does not.
        let client = Client::read(&json!({"label": "Zoe\u{308}\u{323}s"}));
        assert_eq!(client.line(), "Zoe\u{308}\u{323}s");
        let piled = format!("a{} \u{301}b", "\u{301}".repeat(79));
        let client = Client::read(&json!({ "label": piled }));
        assert_eq!(client.line(), "a\u{301}\u{301}\u{301} b");
        let client = Client::read(&json!({"label": "x".repeat(500)}));
        assert_eq!(client.line().chars().count(), LONGEST + 1);
    }

    #[test]
    fn a_request_without_a_code_is_not_offered() {
        let link = |request: Value| json!({"id": "a", "expiresAt": "2026-12-23T10:05:00.000Z", "connectDeviceRequest": request});
        assert!(Request::read(&link(json!({}))).is_none());
        assert!(Request::read(&link(json!({"verificationCode": "AB12"}))).is_some());
    }
}
