//! The browser's profiles, as this device keeps them in the web app's client settings. The server
//! keeps each profile's cookies and storage.

use serde_json::{Value, json};

use crate::client::Call;
use crate::preferences::Device;

pub const PROFILES: &str = "browserProfiles";
pub const DEFAULT: &str = "browserDefaultProfileId";

pub const DEFAULT_ID: &str = "default";
pub const INCOGNITO_ID: &str = "incognito";
pub const NAME_MAX: usize = 48;
pub const COUNT_MAX: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
}

impl Profile {
    #[must_use]
    pub fn built_in(&self) -> bool {
        self.id == DEFAULT_ID || self.id == INCOGNITO_ID
    }
}

/// The ones a person made, as they are kept.
fn made(device: &Device) -> Vec<Value> {
    device
        .value(PROFILES)
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// `resolveBrowserProfiles`: the two that are built in, then the person's, each id once.
#[must_use]
pub fn all(device: &Device) -> Vec<Profile> {
    let profile = |id: &str, name: &str| Profile {
        id: id.to_owned(),
        name: name.to_owned(),
    };
    let mut all = vec![
        profile(DEFAULT_ID, "Default"),
        profile(INCOGNITO_ID, "Incognito"),
    ];
    for one in made(device) {
        if let (Some(id), Some(name)) = (one["id"].as_str(), one["name"].as_str())
            && !all.iter().any(|known| known.id == id)
        {
            all.push(profile(id, name));
        }
    }
    all
}

/// The profile of a new tab: the chosen one, if it is there and kept on disk.
#[must_use]
pub fn default_id(device: &Device) -> String {
    let chosen = device.value(DEFAULT);
    all(device)
        .into_iter()
        .map(|one| one.id)
        .find(|id| chosen == *id && id != INCOGNITO_ID)
        .unwrap_or_else(|| DEFAULT_ID.to_owned())
}

/// Whether the person has made as many as there can be.
#[must_use]
pub fn is_full(device: &Device) -> bool {
    made(device).len() >= COUNT_MAX
}

/// The list with one more profile named after `name`, numbered when that is taken. None at the
/// most there can be.
#[must_use]
pub fn created(device: &Device, id: &str, name: &str) -> Option<Value> {
    let mut list = made(device);
    if list.len() >= COUNT_MAX {
        return None;
    }
    let taken = all(device);
    let free = |candidate: &str| !taken.iter().any(|one| one.name == candidate);
    let name = std::iter::once(name.to_owned())
        .chain((2..).map(|number| format!("{name} {number}")))
        .find(|candidate| free(candidate))?;
    list.push(json!({"id": id, "name": name, "kind": "persistent"}));
    Some(list.into())
}

/// The list with a profile named anew; none when the name is empty.
#[must_use]
pub fn renamed(device: &Device, id: &str, name: &str) -> Option<Value> {
    // The server counts UTF-16 units; a character is not halved.
    let mut units = 0;
    let fits = |one: &char| {
        units += one.len_utf16();
        units <= NAME_MAX
    };
    let name: String = name.trim().chars().take_while(fits).collect();
    let name = name.trim_end();
    if name.is_empty() {
        return None;
    }
    let mut list = made(device);
    for one in &mut list {
        if one["id"] == id {
            one["name"] = name.into();
        }
    }
    Some(list.into())
}

/// The list without a profile.
#[must_use]
pub fn without(device: &Device, id: &str) -> Value {
    let mut list = made(device);
    list.retain(|one| one["id"] != id);
    list.into()
}

/// Deletes a profile's cookies and stored data on the server.
#[must_use]
pub fn clear(id: &str) -> Call {
    Call::change("preview.clearProfile", json!({ "profileId": id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_listed_as_the_web_app_lists_them() {
        let web: Value = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/browser_settings.json"
        ))
        .unwrap();
        for case in web["profiles"].as_array().unwrap() {
            let mut device = Device::default();
            device.set(PROFILES, case["made"].clone());
            device.set(DEFAULT, case["chosen"].clone());
            let listed: Vec<Value> = all(&device)
                .into_iter()
                .map(|one| json!([one.id, one.name]))
                .collect();
            assert_eq!(Value::from(listed), case["all"], "{case}");
            assert_eq!(default_id(&device), case["default"], "{case}");
        }
    }

    #[test]
    fn profiles_are_made_named_chosen_and_taken_away() {
        let mut device = Device::default();
        assert_eq!(default_id(&device), "default");
        for id in ["a", "b"] {
            let list = created(&device, id, "New profile").unwrap();
            device.set(PROFILES, list);
        }
        let names: Vec<String> = all(&device).into_iter().map(|one| one.name).collect();
        assert_eq!(
            names,
            ["Default", "Incognito", "New profile", "New profile 2"]
        );
        device.set(PROFILES, renamed(&device, "a", "  Work  ").unwrap());
        assert_eq!(renamed(&device, "a", "   "), None);
        let long = renamed(&device, "b", &"\u{1f600}".repeat(30)).unwrap();
        assert_eq!(long[1]["name"], "\u{1f600}".repeat(24));
        device.set(DEFAULT, "a".into());
        assert_eq!(default_id(&device), "a");
        // Incognito cannot be the default; a removed one is not.
        device.set(DEFAULT, "incognito".into());
        assert_eq!(default_id(&device), "default");
        device.set(DEFAULT, "a".into());
        device.set(PROFILES, without(&device, "a"));
        assert_eq!(default_id(&device), "default");
        for number in 0..30 {
            if let Some(list) = created(&device, &format!("x{number}"), "x") {
                device.set(PROFILES, list);
            }
        }
        assert_eq!(made(&device).len(), COUNT_MAX);
    }
}
