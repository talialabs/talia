//! What each instance said last, kept in `<base_dir>/caches/<instance>.json`
//! (`providerStatusCache.ts`), so that after a restart it is not shown as
//! unchecked until its first check ends.

use std::io::Write as _;
use std::path::Path;

use serde_json::Value;
use talia_contracts::ServerProvidersItem;

/// What a check found and the settings do not say, so it is taken from the
/// cache (`hydrateCachedProvider`).
const FOUND: [&str; 7] = [
    "installed",
    "version",
    "status",
    "auth",
    "checkedAt",
    "slashCommands",
    "skills",
];

/// The unchecked entry of an instance with what the cached one had found. The
/// cached one counts only while it is of the same instance, driver, switch and
/// kind of sign-in.
#[must_use]
pub fn hydrated(cached: &Value, fresh: Value) -> Value {
    let same = |key: &str| cached[key] == fresh[key];
    let sharing = |entry: &Value| entry["auth"]["subscriptionSharing"].clone();
    if !same("instanceId")
        || !same("driver")
        || fresh["enabled"] != true
        || !same("enabled")
        || sharing(cached) != sharing(&fresh)
    {
        return fresh;
    }
    // The settings give today's custom models; a cached one may be gone.
    let mut models = fresh["models"].as_array().cloned().unwrap_or_default();
    let known: Vec<Value> = models.iter().map(|model| model["slug"].clone()).collect();
    let kept = cached["models"].as_array().into_iter().flatten();
    let kept = kept.filter(|model| model["isCustom"] != true && !known.contains(&model["slug"]));
    models.extend(kept.cloned());
    if sharing(&fresh) == true {
        for model in &mut models {
            if model["supportsAudioInput"] == true {
                model["supportsAudioInput"] = false.into();
            }
        }
    }
    let mut entry = fresh;
    let Some(map) = entry.as_object_mut() else {
        return entry;
    };
    map.shift_remove("message");
    map.insert("models".to_owned(), models.into());
    for key in FOUND {
        match cached.get(key) {
            Some(found) => {
                map.insert(key.to_owned(), found.clone());
            }
            None => {
                map.shift_remove(key);
            }
        }
    }
    let message = cached["message"].as_str();
    if let Some(message) = message.filter(|message| !message.is_empty()) {
        map.insert("message".to_owned(), message.into());
    }
    entry
}

/// The entry kept for `instance`. A file that is missing, empty or does not
/// read is no entry.
pub(crate) fn read(folder: &Path, instance: &str) -> Option<Value> {
    let file = folder.join(format!("{instance}.json"));
    let text = std::fs::read_to_string(&file).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    let entry = serde_json::from_str::<ServerProvidersItem>(&text);
    entry
        .and_then(serde_json::to_value)
        .inspect_err(|error| {
            tracing::warn!(%error, file = %file.display(), "a kept provider status does not read");
        })
        .ok()
}

/// Keeps an instance's entry, which holds nothing of this run of the server
/// alone: the folders' catalogs and a running update are added as it is shown.
pub(crate) fn write(folder: &Path, instance: &str, entry: &Value) {
    let written = || -> std::io::Result<()> {
        std::fs::create_dir_all(folder)?;
        // A reader sees the old file or the new one.
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        writeln!(file, "{}", talia_json::stringify_pretty(entry))?;
        file.persist(folder.join(format!("{instance}.json")))?;
        Ok(())
    };
    if let Err(error) = written() {
        tracing::error!(%error, instance, "a provider's status was not kept");
    }
}
