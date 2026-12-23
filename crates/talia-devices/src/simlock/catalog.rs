//! What a Simlock gateway offers (`SimlockDeviceHost.ts`): the models its
//! workers can make, from `/v1/catalog`, and the phones enrolled in it, from
//! `/v1/status`.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::host::HostDevice;
use crate::model::Platform;

/// A device of the catalog, by what its id names.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Wanted {
    pub(super) platform: Platform,
    pub(super) model: String,
    /// An enrolled phone's, as two phones of one model can run different ones.
    pub(super) os_version: Option<String>,
}

/// `encodeURIComponent`.
pub(crate) fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// `decodeURIComponent`; `None` where that throws.
pub(crate) fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let digit = |byte: u8| char::from(byte).to_digit(16);
            let value = digit(rest.next()?)? * 16 + digit(rest.next()?)?;
            bytes.push(u8::try_from(value).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

const fn name(platform: Platform) -> &'static str {
    match platform {
        Platform::Ios => "ios",
        Platform::Android => "android",
    }
}

fn platform(name: &str) -> Option<Platform> {
    match name {
        "ios" => Some(Platform::Ios),
        "android" => Some(Platform::Android),
        _ => None,
    }
}

fn device(of: Platform, model: &str, os: Option<&str>, version: Option<&str>) -> HostDevice {
    let os = os.map_or_else(String::new, |os| format!("@{}", encode(os)));
    let system = match of {
        Platform::Ios => "iOS",
        Platform::Android => "Android",
    };
    HostDevice {
        id: format!("simlock:{}{os}:{model}", name(of)),
        platform: of,
        name: model.to_owned(),
        version: match version {
            Some(version) if !version.is_empty() => format!("{system} {version}"),
            _ => system.to_owned(),
        },
        booted: false,
        physical: false,
    }
}

/// The device an id of the catalog names; `None` for a lease's id.
pub(super) fn wanted(id: &str) -> Option<Wanted> {
    let rest = id.strip_prefix("simlock:")?;
    let (head, model) = rest.split_once(':')?;
    let (of, os) = match head.split_once('@') {
        Some((of, os)) => (of, Some(os)),
        None => (head, None),
    };
    if model.is_empty() {
        return None;
    }
    Some(Wanted {
        platform: platform(of)?,
        model: model.to_owned(),
        os_version: match os {
            Some(os) => Some(decode(os)?),
            None => None,
        },
    })
}

fn phone_or_tablet(class: Option<&str>) -> bool {
    class.is_none_or(|class| class == "phone" || class == "tablet")
}

pub(super) struct Models {
    pub(super) devices: Vec<HostDevice>,
    /// Every platform that offers virtual devices has some now.
    pub(super) complete: bool,
}

/// The models a worker can make right now.
pub(super) fn models(catalog: &Value) -> Option<Models> {
    #[derive(Deserialize)]
    struct Catalog {
        platforms: Vec<Entry>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Entry {
        platform: String,
        model_runtimes: serde_json::Map<String, Value>,
        model_classes: Option<BTreeMap<String, String>>,
        model_workers: Option<BTreeMap<String, Vec<String>>>,
        virtual_devices: Option<bool>,
    }
    let catalog = Catalog::deserialize(catalog).ok()?;
    let mut devices = Vec::new();
    let mut complete = true;
    for entry in catalog.platforms {
        // A platform of phones only offers no models by design.
        let Some(of) = platform(&entry.platform) else {
            continue;
        };
        if entry.virtual_devices == Some(false) {
            continue;
        }
        let before = devices.len();
        for (model, runtimes) in &entry.model_runtimes {
            let runtimes = Vec::<String>::deserialize(runtimes).ok()?;
            let kind = entry.model_classes.as_ref().and_then(|map| map.get(model));
            let nobody = entry
                .model_workers
                .as_ref()
                .and_then(|map| map.get(model))
                .is_some_and(Vec::is_empty);
            if runtimes.is_empty() || nobody || !phone_or_tablet(kind.map(String::as_str)) {
                continue;
            }
            let newest = runtimes.last().map(String::as_str);
            devices.push(device(of, model, None, newest));
        }
        complete &= devices.len() > before;
    }
    Some(Models { devices, complete })
}

/// One entry per model and OS version of the enrolled phones and tablets a
/// worker can lease now.
pub(super) fn phones(status: &Value) -> Option<Vec<HostDevice>> {
    #[derive(Deserialize)]
    struct Status {
        devices: Option<Vec<Enrolled>>,
        workers: Option<Vec<Worker>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Enrolled {
        spec: Spec,
        state: String,
        physical: bool,
        class: Option<String>,
        worker_id: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Spec {
        platform: String,
        model: String,
        os_version: String,
    }
    #[derive(Deserialize)]
    struct Worker {
        id: String,
        connection: String,
        drained: bool,
    }
    let status = Status::deserialize(status).ok()?;
    let usable: Vec<String> = status
        .workers
        .unwrap_or_default()
        .into_iter()
        .filter(|worker| worker.connection == "connected" && !worker.drained)
        .map(|worker| worker.id)
        .collect();
    let mut phones: Vec<HostDevice> = Vec::new();
    for enrolled in status.devices.unwrap_or_default() {
        let spec = enrolled.spec;
        let Some(of) = platform(&spec.platform) else {
            continue;
        };
        // A phone in any other state cannot be leased right now.
        let leasable = ["ready", "leased", "reclaiming"].contains(&enrolled.state.as_str());
        let reachable = enrolled.worker_id.is_none_or(|id| usable.contains(&id));
        if !enrolled.physical
            || !phone_or_tablet(enrolled.class.as_deref())
            || !leasable
            || !reachable
        {
            continue;
        }
        let os = spec.os_version.as_str();
        let mut phone = device(of, &spec.model, Some(os), Some(os));
        phone.physical = true;
        if !phones.iter().any(|one| one.id == phone.id) {
            phones.push(phone);
        }
    }
    Some(phones)
}
