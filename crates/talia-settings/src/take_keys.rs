//! The API keys of another server's settings, where a person said that they
//! come along: the second half of an import's [`take_in`](crate::take_in).
//!
//! SECURITY: only plain keys come, which one types in and which stay as they
//! are: no sign-in, no token that renews itself or belongs to one sign-in, and
//! no password of a server. A key goes from the other server's secret file to
//! this one's and nowhere else: neither an answer, an error nor a log has one.
//! And it only goes to the same entry, address and all, or somebody else would
//! get it. Only the places are read that the person was told of. A key that is
//! here stays. The agents that run with an account get its
//! key in their environment, as with one that is typed in here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_kernel::{KeysTaken, KeysToTake};

use crate::secret_store::SecretFiles;
use crate::service::SettingsService;
use crate::slots::{Mapped, SECRET_REDACTED, SecretSlot, map_secrets};
use crate::value::{bool_at, str_at};

const INSTANCES: &str = "providerInstances";
const GENERATORS: &str = "textGenerators";
const SPEECH: &str = "cloudSpeechCredentials";
/// How the variables end that hold one, as `OPENAI_API_KEY`.
const VARIABLE: &str = "API_KEY";
/// How the variables end whose secret is no more than that. Any other may be an
/// address, whatever it is called.
const NO_ADDRESS: [&str; 4] = ["KEY", "TOKEN", "SECRET", "PASSWORD"];

/// A place in the settings for an API key.
#[derive(Debug, PartialEq, Eq)]
struct Place {
    /// As an import names it.
    path: String,
    /// The name of its secret.
    secret: String,
    /// The entry that it is of, which has the address it is sent to: the
    /// setting and the id. A key for speech goes to a fixed one.
    entry: Option<(&'static str, String)>,
}

/// The name that [`map_secrets`] gives the one secret in `settings`.
fn secret_name(mut settings: Value) -> Option<String> {
    let mut name = None;
    map_secrets(&mut settings, &mut |slot| {
        name = Some(slot.secret_name.clone());
        keep(slot)
    });
    name
}

fn keep(slot: SecretSlot) -> Mapped {
    Mapped {
        value: slot.value,
        redacted: slot.redacted,
    }
}

/// Whether an account may keep its address as a secret, as some do who have a
/// server of their own. An import does not bring it, and nobody could compare
/// it: the key would go elsewhere.
fn hides_its_address(instance: &Value) -> bool {
    let variables = instance.get("environment").and_then(Value::as_array);
    variables.into_iter().flatten().any(|variable| {
        let name = str_at(variable, "name").unwrap_or_default();
        let name = name.to_ascii_uppercase();
        bool_at(variable, "sensitive") == Some(true)
            && !NO_ADDRESS.iter().any(|end| name.ends_with(end))
    })
}

/// Every place for an API key that `settings` have, but for the accounts that
/// hide where theirs is sent.
fn places(settings: &Value) -> Vec<Place> {
    let mut places = Vec::new();
    let mut add = |setting: &'static str, id: &str, at: &str, alone: Value| {
        if let Some(secret) = secret_name(json!({ setting: { id: alone } })) {
            places.push(Place {
                path: format!("{setting}.{id}{at}"),
                secret,
                entry: (setting != SPEECH).then(|| (setting, id.to_owned())),
            });
        }
    };
    let entries = |setting: &str| {
        let entries = settings.get(setting).and_then(Value::as_object);
        entries.into_iter().flatten()
    };
    for (id, instance) in entries(INSTANCES) {
        if hides_its_address(instance) {
            continue;
        }
        let driver = str_at(instance, "driver").unwrap_or_default();
        if instance.pointer("/config/apiKey").is_some() {
            let alone = json!({"driver": driver, "config": {"apiKey": ""}});
            add(INSTANCES, id, ".config.apiKey", alone);
        }
        let variables = instance.get("environment").and_then(Value::as_array);
        for variable in variables.into_iter().flatten() {
            let name = str_at(variable, "name").unwrap_or_default();
            let is_key = name.to_ascii_uppercase().ends_with(VARIABLE);
            if is_key && bool_at(variable, "sensitive") == Some(true) {
                let alone = json!({"name": name, "value": "", "sensitive": true});
                let alone = json!({"driver": driver, "environment": [alone]});
                add(INSTANCES, id, &format!(".environment.{name}"), alone);
            }
        }
    }
    for (id, generator) in entries(GENERATORS) {
        if generator.get("apiKey").is_some() {
            add(GENERATORS, id, ".apiKey", json!({"apiKey": ""}));
        }
    }
    for (provider, _) in entries(SPEECH) {
        add(SPEECH, provider, "", json!(""));
    }
    places
}

/// The names of the secrets that the server of `settings`, its own file, has
/// saved. One that was typed into the file since is another than the saved one,
/// and that server takes it over when it starts.
fn saved(settings: &Value) -> BTreeSet<String> {
    let mut saved = BTreeSet::new();
    map_secrets(&mut settings.clone(), &mut |slot| {
        let is_typed = !slot.value.is_empty() && slot.value != SECRET_REDACTED;
        if slot.sensitive && slot.redacted && !is_typed {
            saved.insert(slot.secret_name.clone());
        }
        keep(slot)
    });
    saved
}

/// The paths of the keys that can come: see [`talia_kernel::SettingsWriter`].
/// Where an address became a secret in `copy`, as it has a password in it, it
/// is empty there.
pub(crate) fn paths(settings: &Value, copy: &Value) -> Vec<String> {
    let saved = saved(settings);
    let open: BTreeSet<String> = { places(copy).into_iter() }
        .map(|place| place.path)
        .collect();
    { places(settings).into_iter() }
        .filter(|place| saved.contains(&place.secret) && open.contains(&place.path))
        .map(|place| place.path)
        .collect()
}

/// `settings` with every secret empty, to compare entries but for them.
pub(crate) fn bare(settings: &Value) -> Value {
    let mut bare = settings.clone();
    map_secrets(&mut bare, &mut |slot| Mapped {
        value: match slot.sensitive {
            true => String::new(),
            false => slot.value,
        },
        redacted: false,
    });
    bare
}

/// `mine` with the keys `found`, each at its place, where that is empty and the
/// entry is the same in `theirs`.
fn filled(mine: &Value, theirs: &Value, found: &[(Place, String)]) -> (Value, KeysTaken) {
    let (bare_mine, bare_theirs) = (bare(mine), bare(theirs));
    let is_same = |place: &Place| match &place.entry {
        None => true,
        Some((setting, id)) => {
            let of = |settings: &Value| settings.get(setting)?.get(id).cloned();
            let mine = of(&bare_mine);
            mine.is_some() && mine == of(&bare_theirs)
        }
    };
    let (can, apart): (Vec<_>, Vec<_>) = { found.iter() }.partition(|(place, _)| is_same(place));
    let found: BTreeMap<&str, (&str, &str)> = { can.into_iter() }
        .map(|(place, key)| (&*place.secret, (&*place.path, &**key)))
        .collect();
    let mut keys = KeysTaken {
        apart: apart.iter().map(|(place, _)| place.path.clone()).collect(),
        ..KeysTaken::default()
    };
    let mut next = mine.clone();
    map_secrets(&mut next, &mut |slot| {
        let Some((path, key)) = found.get(&*slot.secret_name) else {
            return keep(slot);
        };
        if !slot.sensitive || slot.redacted || !slot.value.is_empty() {
            keys.here.push((*path).to_owned());
            return keep(slot);
        }
        keys.taken.push((*path).to_owned());
        Mapped {
            value: (*key).to_owned(),
            redacted: false,
        }
    });
    (next, keys)
}

/// Reads the keys of `theirs` that have one of the places `wanted` from the
/// secret files in `state`, which it only reads. Also answers with those of the
/// places that give none.
fn read(theirs: &Value, wanted: &[String], state: &Path) -> (Vec<(Place, String)>, Vec<String>) {
    let files = SecretFiles::new(state);
    let mut failed: BTreeSet<String> = wanted.iter().cloned().collect();
    let mut found = Vec::new();
    for place in places(theirs) {
        if !failed.contains(&place.path) {
            continue;
        }
        let key = files.get_of_another(&place.secret).ok().flatten();
        let key = key.and_then(|key| String::from_utf8(key).ok());
        if let Some(key) = key.filter(|key| !key.is_empty() && key != SECRET_REDACTED) {
            failed.remove(&place.path);
            found.push((place, key));
        }
    }
    (found, failed.into_iter().collect())
}

impl SettingsService {
    /// Copies `wanted`, API keys of another server, to the entries that are the
    /// same here and have none. `theirs` are its settings in the stored form.
    /// `None` when none could be looked for.
    pub(crate) async fn take_keys(
        self: &Arc<Self>,
        theirs: Value,
        wanted: KeysToTake<'_>,
    ) -> Option<KeysTaken> {
        let (state, wanted) = (wanted.state.to_owned(), wanted.places.to_vec());
        let read = tokio::task::spawn_blocking(move || {
            let (found, failed) = read(&theirs, &wanted, &state);
            (theirs, found, failed)
        });
        let (theirs, found, failed) = read.await.ok()?;
        let paths: Vec<String> = found.iter().map(|(place, _)| place.path.clone()).collect();
        let mut keys = KeysTaken::default();
        if !found.is_empty() {
            let (told, hears) = std::sync::mpsc::channel();
            let changed = self.change(move |current| {
                let (next, keys) = filled(current, &theirs, &found);
                // The one who asked waits for it.
                let _ = told.send(keys);
                Ok(next)
            });
            match changed.await {
                Ok(_) => keys = hears.recv().unwrap_or_default(),
                // What it says besides may quote a value.
                Err(error) => {
                    let operation = error.operation;
                    tracing::warn!(operation, "the API keys of an import were not saved");
                    keys.failed = paths;
                }
            }
        }
        keys.failed.extend(failed);
        let all = [
            &mut keys.taken,
            &mut keys.here,
            &mut keys.apart,
            &mut keys.failed,
        ];
        for paths in all {
            paths.sort();
        }
        Some(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::encode;

    fn settings() -> Value {
        json!({
            "providerInstances": {
                "work": {"driver": "claudeAgent", "environment": [
                    {"name": "ANTHROPIC_API_KEY", "value": "", "sensitive": true},
                    {"name": "ANTHROPIC_BASE_URL", "value": "https://one.example"},
                    {"name": "ANTHROPIC_AUTH_TOKEN", "value": "", "sensitive": true},
                ]},
                "google": {"driver": "antigravity", "config": {"apiKey": ""}},
                "open": {"driver": "opencode", "config": {"serverPassword": ""}},
            },
            "textGenerators": {"local": {"baseUrl": "https://two.example", "apiKey": ""}},
            "usageLimitSources": {"hub": {"url": "https://three.example", "managementKey": ""}},
            "sourceControlHosts": {"github": {"tokens": {"github.com": ""}, "signIns": {}}},
            "easDeviceHosts": [{"id": "eas", "accessToken": ""}],
            "simlockDeviceHosts": [{"id": "lock", "agentToken": ""}],
            "cloudSpeechCredentials": {"openai": "", "xai": ""},
        })
    }

    fn paths_of(settings: &Value) -> Vec<String> {
        { places(settings).into_iter() }
            .map(|place| place.path)
            .collect()
    }

    /// No password, no token, no sign-in, and no key that rules a server.
    #[test]
    fn only_plain_api_keys_have_a_place() {
        assert_eq!(
            paths_of(&settings()),
            [
                "providerInstances.work.environment.ANTHROPIC_API_KEY",
                "providerInstances.google.config.apiKey",
                "textGenerators.local.apiKey",
                "cloudSpeechCredentials.openai",
                "cloudSpeechCredentials.xai",
            ]
        );
        let named = places(&settings());
        let of_variable = format!(
            "provider-env-{}-{}",
            encode("work"),
            encode("ANTHROPIC_API_KEY")
        );
        assert_eq!(named[0].secret, of_variable);
        assert_eq!(named[3].secret, "voice-cloud-openai");
        assert_eq!(named[3].entry, None);
    }

    /// It may be one whatever its name says.
    #[test]
    fn a_key_whose_address_may_be_a_secret_stays() {
        for name in ["ANTHROPIC_BASE_URL", "GATEWAY", "proxy_addr"] {
            let mut theirs = settings();
            let variable = &mut theirs["providerInstances"]["work"]["environment"][1];
            *variable = json!({"name": name, "value": "", "sensitive": true});
            assert!(!paths_of(&theirs).contains(&WORK.to_owned()), "{name}");
            assert_eq!(paths_of(&theirs).len(), 4);
        }
    }

    /// The file says which are saved. What is typed into it since is another one.
    #[test]
    fn only_a_saved_key_can_come() {
        let mut theirs = settings();
        assert_eq!(paths(&theirs, &settings()), [""; 0]);
        let work = &mut theirs["providerInstances"]["work"]["environment"][0];
        work["valueRedacted"] = json!(true);
        theirs["textGenerators"]["local"]["apiKey"] = json!("typed since");
        theirs["cloudSpeechCredentials"]["xai"] = json!(SECRET_REDACTED);
        assert_eq!(
            paths(&theirs, &settings()),
            [WORK, "cloudSpeechCredentials.xai"]
        );
        // The address has a password in it, so it does not come.
        let mut copy = settings();
        copy["providerInstances"]["work"]["environment"][1] =
            json!({"name": "ANTHROPIC_BASE_URL", "value": "", "sensitive": true});
        assert_eq!(paths(&theirs, &copy), ["cloudSpeechCredentials.xai"]);
        let work = &mut theirs["providerInstances"]["work"]["environment"][0];
        work["value"] = json!("typed since");
        assert_eq!(paths(&theirs, &settings()), ["cloudSpeechCredentials.xai"]);
    }

    /// Another key may be there by then, which nobody was told of.
    #[test]
    fn nothing_but_the_wanted_places_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let files = SecretFiles::new(folder.path());
        for place in places(&settings()) {
            files.set(&place.secret, place.path.as_bytes()).unwrap();
        }
        let missing = "providerInstances.gone.config.apiKey".to_owned();
        let wanted = [WORK.to_owned(), missing.clone()];
        let (found, failed) = read(&settings(), &wanted, folder.path());
        let found: Vec<&str> = { found.iter() }.map(|(_, key)| &**key).collect();
        assert_eq!((found, failed), (vec![WORK], vec![missing]));
        assert_eq!(read(&settings(), &[], folder.path()), (vec![], vec![]));
    }

    const WORK: &str = "providerInstances.work.environment.ANTHROPIC_API_KEY";

    /// Fills `mine` with a key for every place that `theirs` has.
    fn between(theirs: &Value, mine: &Value) -> (Value, KeysTaken) {
        let found = { places(theirs).into_iter() }
            .map(|place| {
                let key = format!("key of {}", place.path);
                (place, key)
            })
            .collect::<Vec<_>>();
        filled(mine, theirs, &found)
    }

    /// The same with [`settings`] and a copy that `change` made another.
    fn with(change: impl FnOnce(&mut Value)) -> (Value, KeysTaken) {
        let mut mine = settings();
        change(&mut mine);
        between(&settings(), &mine)
    }

    #[test]
    fn a_key_comes_only_to_the_same_entry() {
        let (next, keys) = with(|_| {});
        assert_eq!(keys.taken.len(), 5);
        assert_eq!((keys.here.len(), keys.apart.len()), (0, 0));
        let of_work = &next["providerInstances"]["work"]["environment"];
        let key = format!("key of {WORK}");
        assert_eq!(of_work[0]["value"], key);
        // What is no API key stays empty.
        assert_eq!(of_work[2]["value"], "");
        assert_eq!(
            next["providerInstances"]["open"]["config"]["serverPassword"],
            ""
        );
        assert_eq!(next["usageLimitSources"], settings()["usageLimitSources"]);
        assert_eq!(next["sourceControlHosts"], settings()["sourceControlHosts"]);

        // Another address, or none here at all.
        let (next, keys) = with(|mine| {
            mine["providerInstances"]["work"]["environment"][1]["value"] =
                json!("https://elsewhere.example");
            mine["textGenerators"]["local"]["baseUrl"] = json!("https://elsewhere.example");
            mine["providerInstances"]
                .as_object_mut()
                .unwrap()
                .remove("google");
        });
        assert_eq!(
            keys.taken,
            [
                "cloudSpeechCredentials.openai",
                "cloudSpeechCredentials.xai"
            ]
        );
        // They are named, so that nobody thinks that there are none.
        assert_eq!(keys.apart.len(), 3);
        assert!(keys.apart.contains(&WORK.to_owned()), "{keys:?}");
        assert!(!next.to_string().contains("key of providerInstances"));
        assert!(!next.to_string().contains("key of textGenerators"));
    }

    #[test]
    fn a_key_that_is_here_stays() {
        let (next, keys) = with(|mine| {
            let work = &mut mine["providerInstances"]["work"]["environment"][0];
            work["valueRedacted"] = json!(true);
            mine["cloudSpeechCredentials"]["openai"] = json!(SECRET_REDACTED);
            mine["textGenerators"]["local"]["apiKey"] = json!("typed here");
        });
        assert_eq!(
            keys.here,
            [
                WORK,
                "textGenerators.local.apiKey",
                "cloudSpeechCredentials.openai",
            ]
        );
        let work = &next["providerInstances"]["work"]["environment"][0];
        assert_eq!(
            (&work["value"], &work["valueRedacted"]),
            (&json!(""), &json!(true))
        );
        assert_eq!(next["cloudSpeechCredentials"]["openai"], SECRET_REDACTED);
        assert_eq!(next["textGenerators"]["local"]["apiKey"], "typed here");
    }
}
