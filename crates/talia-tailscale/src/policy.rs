//! Whether the administrator of this computer lets other devices in: the part of
//! upstream's managed policy that Tailscale Serve asks for
//! (`packages/shared/src/managedPolicyFile.ts`, `contracts/src/managedPolicy.ts`,
//! `limits.clients`). Nothing else of the policy is enforced by talia.
//!
//! As upstream, a policy that is not wholly understood allows nothing: a key that
//! this version does not know can be a restriction.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use talia_prims::Clock;
use talia_prims::js::trim;

/// Upstream's own places: an administrator writes one policy for both.
const FILE: &str = if cfg!(target_os = "macos") {
    "/Library/Application Support/T3Code/policy.json"
} else {
    "/etc/t3code/policy.json"
};
const PROFILE: &str = "/Library/Managed Preferences/com.t3tools.t3code.plist";
/// An absolute path: an earlier one of `PATH` could say that there is no policy.
const PLUTIL: &str = "/usr/bin/plutil";
const PLUTIL_LIMIT: Duration = Duration::from_secs(10);

/// Where a policy can be.
#[derive(Clone, Debug)]
pub struct Places {
    pub file: PathBuf,
    /// A configuration profile's, and what turns it into JSON. macOS alone.
    pub profile: Option<(PathBuf, PathBuf)>,
}

impl Default for Places {
    fn default() -> Self {
        Self {
            file: FILE.into(),
            profile: cfg!(target_os = "macos").then(|| (PROFILE.into(), PLUTIL.into())),
        }
    }
}

/// Why no other device may be let in, for a person; None where one may.
pub async fn denial(places: &Places, clock: &dyn Clock) -> Option<String> {
    let unusable = |path: &Path, why: &str| {
        format!(
            "The policy that an administrator set for this computer ({}) cannot be used: {why}. \
             Until it is repaired talia opens nothing to other devices.",
            path.display()
        )
    };
    let profile = match &places.profile {
        Some((profile, plutil)) => match of_profile(profile, plutil, clock).await {
            Ok(found) => found.map(|found| (profile, found)),
            Err(why) => return Some(unusable(profile, why)),
        },
        None => None,
    };
    let file = match std::fs::read_to_string(&places.file) {
        Ok(text) => Some((&places.file, serde_json::from_str(&text).ok())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Some(unusable(&places.file, "the file cannot be read")),
    };
    let (path, document) = match (profile, file) {
        (Some((path, _)), Some(_)) => {
            return Some(unusable(path, "there is a policy file as well"));
        }
        (Some((path, document)), None) => (path, Some(document)),
        (None, Some(found)) => found,
        (None, None) => return None,
    };
    let document =
        document.and_then(|document| serde_json::from_value::<Keyed<Document>>(document).ok());
    let Some(Keyed(document)) = document else {
        let why = "it is not valid JSON or has something that this version does not know";
        return Some(unusable(path, why));
    };
    let clients = document.limits.and_then(|limits| limits.0.clients)?;
    let remote = clients.0.iter().any(|client| client.0 == "remote");
    (!remote).then(|| {
        format!(
            "{}'s policy does not allow connecting from other devices.",
            document.organization.0
        )
    })
}

/// What a configuration profile holds, `None` without one.
async fn of_profile(
    profile: &Path,
    plutil: &Path,
    clock: &dyn Clock,
) -> Result<Option<Value>, &'static str> {
    match profile.try_exists() {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(_) => return Err("the profile cannot be checked"),
    }
    let asked = tokio::process::Command::new(plutil)
        .args(["-convert", "json", "-o", "-"])
        .arg(profile)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let said = talia_prims::timeout(clock, PLUTIL_LIMIT, asked).await;
    let said = match said {
        Some(Ok(said)) if said.status.success() => said.stdout,
        _ => return Err("the profile cannot be read"),
    };
    let said = serde_json::from_slice(&said).map_err(|_| "the profile cannot be read")?;
    Ok(Some(unwrap_forced(said)))
}

/// macOS writes keys of its own beside the profile's.
fn without_profile_keys(value: Value) -> Value {
    let Value::Object(object) = value else {
        return value;
    };
    let own = |name: &String| !name.starts_with("Payload") && !name.starts_with('_');
    let kept: Map<_, _> = { object.into_iter() }
        .filter(|(name, _)| own(name))
        .collect();
    Value::Object(kept)
}

/// A profile of the older kind has the keys under `Forced[0].mcx_preference_settings`.
fn unwrap_forced(value: Value) -> Value {
    let value = without_profile_keys(value);
    let forced = || {
        let object = value.as_object().filter(|object| object.len() == 1)?;
        let [only] = object.get("Forced")?.as_array()?.as_slice() else {
            return None;
        };
        let only = only.as_object().filter(|only| only.len() == 1)?;
        only.get("mcx_preference_settings").cloned()
    };
    match forced() {
        Some(settings) => without_profile_keys(settings),
        None => value,
    }
}

/// A key may be missing, but not null.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

/// An object: a struct alone would take a list for one as well.
struct Keyed<T>(T);

impl<'de, T: DeserializeOwned> Deserialize<'de> for Keyed<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let object = Map::deserialize(from)?;
        let read = serde_json::from_value(Value::Object(object));
        read.map(Self).map_err(D::Error::custom)
    }
}

/// `ManagedPolicyDocument`, of which most is only looked at for its form.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Document {
    #[serde(rename = "schemaVersion")]
    _schema_version: One,
    organization: Text,
    #[serde(default, rename = "supportUrl", deserialize_with = "given")]
    _support_url: Option<Text>,
    #[serde(default, rename = "settings", deserialize_with = "given")]
    _settings: Option<BTreeMap<String, Keyed<Setting>>>,
    #[serde(default, deserialize_with = "given")]
    limits: Option<Keyed<Limits>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setting {
    #[serde(rename = "value")]
    _value: Value,
    #[serde(rename = "locked")]
    _locked: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Limits {
    #[serde(default, rename = "maxRuntimeMode", deserialize_with = "given")]
    _max_runtime_mode: Option<Mode>,
    #[serde(default, deserialize_with = "given")]
    clients: Option<AtLeastOne<Client>>,
    #[serde(default, rename = "connect", deserialize_with = "given")]
    _connect: Option<bool>,
    #[serde(default, rename = "webhookTasks", deserialize_with = "given")]
    _webhook_tasks: Option<bool>,
    #[serde(default, rename = "telemetry", deserialize_with = "given")]
    _telemetry: Option<bool>,
    #[serde(default, rename = "browserCookieImport", deserialize_with = "given")]
    _browser_cookie_import: Option<bool>,
    #[serde(default, rename = "previewTunnel", deserialize_with = "given")]
    _preview_tunnel: Option<bool>,
    #[serde(default, rename = "worktreeLayoutCommands", deserialize_with = "given")]
    _worktree_layout_commands: Option<bool>,
    #[serde(default, rename = "linkedEnvironments", deserialize_with = "given")]
    _linked_environments: Option<bool>,
    #[serde(default, rename = "providers", deserialize_with = "given")]
    _providers: Option<Keyed<Providers>>,
    #[serde(default, rename = "updates", deserialize_with = "given")]
    _updates: Option<Keyed<Updates>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Providers {
    #[serde(default, rename = "allowedDrivers", deserialize_with = "given")]
    _allowed_drivers: Option<AtLeastOne<Driver>>,
    #[serde(default, rename = "instances", deserialize_with = "given")]
    _instances: Option<BTreeMap<Driver, Keyed<Instance>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Instance {
    #[serde(rename = "locked")]
    _locked: bool,
    #[serde(default, rename = "environment", deserialize_with = "given")]
    _environment: Option<Vec<Keyed<Variable>>>,
    #[serde(default, rename = "binaryPath", deserialize_with = "given")]
    _binary_path: Option<Text>,
    #[serde(default, rename = "launchArgs", deserialize_with = "given")]
    _launch_args: Option<Text>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Variable {
    #[serde(rename = "name")]
    _name: VariableName,
    #[serde(rename = "value")]
    _value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Updates {
    #[serde(rename = "mode")]
    _mode: UpdatesMode,
    #[serde(default, rename = "feedUrl", deserialize_with = "given")]
    _feed_url: Option<HttpsUrl>,
    #[serde(default, rename = "allowNightly", deserialize_with = "given")]
    _allow_nightly: Option<bool>,
}

/// A value that has to pass a look.
macro_rules! checked {
    ($(#[$about:meta])* $name:ident($of:ty), $read:expr) => {
        $(#[$about])*
        #[derive(PartialEq, Eq, PartialOrd, Ord)]
        struct $name($of);

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                let read: fn(Value) -> Option<$of> = $read;
                let read = read(Value::deserialize(from)?);
                read.map(Self).ok_or_else(|| D::Error::custom(stringify!($name)))
            }
        }
    };
}

fn text(value: &Value) -> Option<String> {
    let text = trim(value.as_str()?);
    (!text.is_empty()).then(|| text.to_owned())
}

/// One of these words.
fn one_of(value: &Value, words: &[&str]) -> Option<String> {
    let word = value.as_str().filter(|word| words.contains(word))?;
    Some(word.to_owned())
}

/// `/^[first][A-Za-z0-9…]*$/` up to a length.
fn name(value: &Value, longest: usize, first: &str, more: &str) -> Option<String> {
    let name = text(value)?;
    let fits = |letter: char, others: &str| letter.is_ascii_alphabetic() || others.contains(letter);
    let mut letters = name.chars();
    let good = letters.next().is_some_and(|letter| fits(letter, first))
        && letters.all(|letter| letter.is_ascii_digit() || fits(letter, more));
    (good && name.len() <= longest).then_some(name)
}

checked!(
    /// `ManagedPolicyClient`.
    Client(String),
    |value| one_of(&value, &["desktop", "local-browser", "remote"])
);
checked!(
    /// `RuntimeMode`.
    Mode(String),
    |value| {
        let modes = [
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ];
        one_of(&value, &modes)
    }
);
checked!(UpdatesMode(String), |value| one_of(
    &value,
    &["auto", "off"]
));
checked!(One(()), |value| (value.as_f64() == Some(1.0)).then_some(()));
checked!(
    /// `TrimmedNonEmptyString`.
    Text(String),
    |value| text(&value)
);
checked!(
    /// `ProviderDriverKind`.
    Driver(String),
    |value| name(&value, 64, "", "_-")
);
checked!(
    /// `ProviderInstanceEnvironmentVariableName`.
    VariableName(String),
    |value| name(&value, 128, "_", "_")
);
checked!(HttpsUrl(String), |value| {
    let url = text(&value)?;
    let host = url.get(8..)?.chars().next()?;
    let good = url.get(..8)?.eq_ignore_ascii_case("https://")
        && host != '/'
        && !trim(&host.to_string()).is_empty();
    good.then_some(url)
});

/// `NonEmptyArray`.
struct AtLeastOne<T>(Vec<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for AtLeastOne<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let all = Vec::deserialize(from)?;
        match all.is_empty() {
            true => Err(D::Error::custom("an empty list")),
            false => Ok(Self(all)),
        }
    }
}
