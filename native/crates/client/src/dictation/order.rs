//! The microphones in the order the person gave them (the web app's `microphoneOrder.ts`): the
//! first one that is there records. The system's default is one of them, and is always there.

use serde::{Deserialize, Serialize};

use super::ChosenMicrophone;

/// One row of the order, kept as the web app keeps it (`VoiceMicrophoneEntry`).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Entry {
    Default,
    Device {
        #[serde(rename = "deviceId")]
        id: String,
        label: String,
    },
}

impl Entry {
    /// What tells the rows apart.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Default => "default".to_owned(),
            Self::Device { id, .. } => format!("device:{id}"),
        }
    }
}

/// Ids that stand for the system's default.
fn is_alias(id: &str) -> bool {
    matches!(id, "" | "default" | "communications")
}

/// The saved order with each row once and the system's default among them; with nothing saved,
/// what was chosen before there was an order (`microphoneOrder`).
#[must_use]
pub fn order(saved: &[Entry], legacy: Option<&str>) -> Vec<Entry> {
    if saved.is_empty() {
        let legacy = legacy.filter(|id| !id.is_empty()).map(|id| Entry::Device {
            id: id.to_owned(),
            label: String::new(),
        });
        return legacy.into_iter().chain([Entry::Default]).collect();
    }
    let mut order: Vec<Entry> = Vec::new();
    for entry in saved {
        if !order.iter().any(|one| one.key() == entry.key()) {
            order.push(entry.clone());
        }
    }
    if !order.contains(&Entry::Default) {
        order.push(Entry::Default);
    }
    order
}

/// The order with the devices seen for the first time directly below the system's default, and
/// with the names they have now (`rememberMicrophones`). None when nothing changes.
#[must_use]
pub fn remember(order: &[Entry], devices: &[ChosenMicrophone]) -> Option<Vec<Entry>> {
    let mut next = order.to_vec();
    let default = order.iter().position(|one| *one == Entry::Default);
    let mut insert = default.map_or(0, |at| at + 1);
    let mut changed = false;
    for device in devices {
        if device.name.is_empty() || is_alias(&device.id) {
            continue;
        }
        let entry = Entry::Device {
            id: device.id.clone(),
            label: device.name.clone(),
        };
        match next.iter().position(|one| one.key() == entry.key()) {
            Some(at) if next[at] == entry => continue,
            Some(at) => next[at] = entry,
            None => {
                next.insert(insert, entry);
                insert += 1;
            }
        }
        changed = true;
    }
    changed.then_some(next)
}

/// The row that records: the first whose device is there (`preferredMicrophone`). Where no device
/// says its id, the first as it was saved.
#[must_use]
pub fn preferred<'a>(order: &'a [Entry], devices: &[ChosenMicrophone]) -> &'a Entry {
    let first = if devices.iter().all(|one| one.id.is_empty()) {
        order.first()
    } else {
        order.iter().find(|entry| match entry {
            Entry::Default => true,
            Entry::Device { id, .. } => devices.iter().any(|one| one.id == *id),
        })
    };
    first.unwrap_or(&Entry::Default)
}

/// The id to record from; none for the system's default.
#[must_use]
pub fn preferred_id<'a>(order: &'a [Entry], devices: &[ChosenMicrophone]) -> Option<&'a str> {
    match preferred(order, devices) {
        Entry::Device { id, .. } if !id.is_empty() => Some(id),
        _ => None,
    }
}

/// The order with the row of `key` moved by `steps`, as far as there is room
/// (`moveMicrophone`). None when it stays where it is.
#[must_use]
pub fn moved(order: &[Entry], key: &str, steps: isize) -> Option<Vec<Entry>> {
    let from = order.iter().position(|one| one.key() == key)?;
    let to = from.saturating_add_signed(steps).min(order.len() - 1);
    (from != to).then(|| {
        let mut next = order.to_vec();
        let entry = next.remove(from);
        next.insert(to, entry);
        next
    })
}

/// The order without the named microphone of `key`; the system's default stays
/// (`forgetMicrophone`).
#[must_use]
pub fn forgotten(order: &[Entry], key: &str) -> Vec<Entry> {
    let stays = |one: &&Entry| key == "default" || one.key() != key;
    order.iter().filter(stays).cloned().collect()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn read<T: for<'a> Deserialize<'a>>(value: &Value) -> T {
        T::deserialize(value).expect("as the script wrote it")
    }

    #[test]
    fn the_order_is_the_web_apps() {
        let text = include_str!("../../tests/upstream/expected/microphones.json");
        let cases: Vec<Value> = serde_json::from_str(text).expect("JSON");
        assert!(cases.len() > 100);
        for case in &cases {
            let saved: Vec<Entry> = read(&case["saved"]);
            let devices = case["devices"].as_array().expect("devices").iter();
            let devices: Vec<ChosenMicrophone> = devices
                .map(|one| ChosenMicrophone {
                    id: read(&one["deviceId"]),
                    name: read(&one["label"]),
                })
                .collect();
            let order = order(&saved, case["legacy"].as_str());
            assert_eq!(order, read::<Vec<Entry>>(&case["order"]), "{case}");
            let remembered = remember(&order, &devices).unwrap_or_else(|| order.clone());
            assert_eq!(
                remembered,
                read::<Vec<Entry>>(&case["remembered"]),
                "{case}"
            );
            let id = preferred_id(&remembered, &devices).unwrap_or_default();
            assert_eq!(id, case["preferred"], "{case}");
            let key: String = read(&case["key"]);
            let steps = isize::try_from(case["steps"].as_i64().expect("steps")).expect("small");
            let after = moved(&order, &key, steps).unwrap_or_else(|| order.clone());
            assert_eq!(after, read::<Vec<Entry>>(&case["moved"]), "{case}");
            let after = forgotten(&order, &key);
            assert_eq!(after, read::<Vec<Entry>>(&case["forgotten"]), "{case}");
        }
    }
}
