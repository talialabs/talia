//! What of the last snapshot survives a new check (`mergeProviderSnapshot` in
//! `ProviderRegistry.ts`): a check that did not succeed, or one that may not
//! have listed every model, keeps the models already offered.

use serde_json::Value;

fn models(snapshot: &Value) -> &[Value] {
    snapshot["models"].as_array().map_or(&[], Vec::as_slice)
}

fn has_options(model: &Value) -> bool {
    model["capabilities"]["optionDescriptors"]
        .as_array()
        .is_some_and(|options| !options.is_empty())
}

/// A select without a chosen value keeps the one chosen before.
fn keep_chosen(model: &mut Value, previous: &Value) {
    let Some(before) = previous["capabilities"]["optionDescriptors"].as_array() else {
        return;
    };
    let descriptors = model
        .pointer_mut("/capabilities/optionDescriptors")
        .and_then(Value::as_array_mut);
    for descriptor in descriptors.into_iter().flatten() {
        if descriptor["type"] != "select" || descriptor.get("currentValue").is_some() {
            continue;
        }
        let chosen = before
            .iter()
            .find(|old| old["id"] == descriptor["id"] && old["type"] == "select")
            .and_then(|old| old.get("currentValue"))
            .filter(|chosen| {
                descriptor["options"]
                    .as_array()
                    .is_some_and(|options| options.iter().any(|option| option["id"] == **chosen))
            });
        if let Some(chosen) = chosen {
            descriptor["currentValue"] = chosen.clone();
        }
    }
}

/// `shouldRetainMissingProviderModels`: whether what `next` does not list is
/// still offered. Each driver tells in its own way that a list is not the whole.
fn retains(next: &Value) -> bool {
    let is = |status: &str| next["status"] == status;
    let (enabled, installed) = (next["enabled"] == true, next["installed"] == true);
    let auth = &next["auth"]["status"];
    match next["driver"].as_str().unwrap_or_default() {
        // Pi's account is known only once its list was read.
        "pi" => !(installed && (is("ready") || is("warning")) && auth != "unknown"),
        // Only a completed discovery names the sessions.
        "acpRegistry" => !(installed && is("ready") && !next["nativeSessions"].is_null()),
        // Ready once the account is confirmed, listed or not.
        "kiro" => true,
        "claudeAgent" => !is("ready") || next["modelsIncomplete"] == true,
        driver @ ("antigravity" | "codex" | "opencode") => {
            let (antigravity, opencode) = (driver == "antigravity", driver == "opencode");
            // What an account offered is not offered without one.
            if !opencode && (!enabled || auth == "unauthenticated") {
                return false;
            }
            // Antigravity's health check signs in to nothing and lists nothing.
            (antigravity && is("warning") && auth == "unknown")
                || (enabled && !installed && is("warning"))
                || (installed && (is("error") || (!antigravity && is("warning"))))
        }
        _ => !(installed && is("ready")),
    }
}

/// `carrySavedAntigravityAccount`: the account and the status to show when the
/// check says nothing of an account that was signed in.
fn saved_account(previous: &Value, next: &Value) -> Option<(Value, Value)> {
    let of_google = next["driver"] == "antigravity" && previous["driver"] == "antigravity";
    let (auth, before) = (&next["auth"], &previous["auth"]);
    let installed = next["installed"] == true;
    let applies = of_google
        && next["enabled"] == true
        && auth["status"] == "unknown"
        && before["status"] == "authenticated"
        && (auth["type"].is_null() || auth["type"] == before["type"])
        && (installed || next["status"] == "warning");
    if !applies {
        return None;
    }
    let status = if installed && next["status"] == "warning" {
        "ready".into()
    } else {
        next["status"].clone()
    };
    let mut account = before.clone();
    // Limits that were read name the account they are of.
    if !next["usageLimits"].is_null()
        && let Some(account) = account.as_object_mut()
    {
        match auth.get("email") {
            Some(email) => account.insert("email".to_owned(), email.clone()),
            None => account.shift_remove("email"),
        };
    }
    Some((account, status))
}

pub fn snapshots(previous: &Value, mut next: Value) -> Value {
    // Another way to pay: nothing of what the old one offered is kept.
    if previous["auth"]["subscriptionSharing"] != next["auth"]["subscriptionSharing"] {
        return next;
    }
    let retain = retains(&next);
    let needs_update: Vec<&str> = next["updateRequiredModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["slug"].as_str())
        .collect();
    // A source that says why it is not there takes its models with it.
    let unavailable: Vec<&str> = next["subProviders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|source| !source["unavailableReason"].is_null())
        .filter_map(|source| source["name"].as_str())
        .collect();
    let retainable: Vec<Value> = models(previous)
        .iter()
        .filter(|model| {
            let source = model["subProvider"].as_str().unwrap_or_default();
            model["isCustom"] != true
                && !needs_update
                    .iter()
                    .any(|slug| model["slug"].as_str() == Some(*slug))
                && !unavailable.contains(&source)
        })
        .cloned()
        .collect();

    let listed = models(&next).to_vec();
    let merged = if retain && listed.is_empty() && !retainable.is_empty() {
        retainable
    } else {
        let keep_default =
            !listed.is_empty() && !listed.iter().any(|model| model["isDefault"] == true);
        let slugs: Vec<Value> = listed.iter().map(|model| model["slug"].clone()).collect();
        let mut merged: Vec<Value> = listed
            .into_iter()
            .map(|mut model| {
                let Some(before) = models(previous)
                    .iter()
                    .find(|old| old["slug"] == model["slug"])
                else {
                    return model;
                };
                if !has_options(&model) && has_options(before) {
                    model["capabilities"] = before["capabilities"].clone();
                } else {
                    keep_chosen(&mut model, before);
                }
                if keep_default && before["isDefault"] == true {
                    model["isDefault"] = true.into();
                    let mut aliases: Vec<Value> = Vec::new();
                    for alias in [&model["aliases"], &before["aliases"]]
                        .into_iter()
                        .filter_map(Value::as_array)
                        .flatten()
                    {
                        if !aliases.contains(alias) {
                            aliases.push(alias.clone());
                        }
                    }
                    if !aliases.is_empty() {
                        model["aliases"] = aliases.into();
                    }
                }
                model
            })
            .collect();
        if retain {
            merged.extend(
                retainable
                    .into_iter()
                    .filter(|model| !slugs.contains(&model["slug"])),
            );
        }
        merged
    };

    // What OpenCode did not get round to listing stays as it was.
    if retain && next["driver"] == "opencode" {
        for field in ["slashCommands", "skills"] {
            if next[field].as_array().is_some_and(Vec::is_empty) && !previous[field].is_null() {
                next[field] = previous[field].clone();
            }
        }
    }
    let signed_out = next["auth"]["status"] == "unauthenticated";
    if let Some((account, status)) = saved_account(previous, &next) {
        if status == "ready"
            && let Some(next) = next.as_object_mut()
        {
            next.shift_remove("message");
        }
        next["auth"] = account;
        next["status"] = status;
    }
    // One failed check after a ready one is often transient.
    let failed = next["status"] == "error" || next["status"] == "warning";
    let retained = next["enabled"] == true
        && next["installed"] == true
        && failed
        && !signed_out
        && !merged.is_empty()
        && (previous["status"] == "ready"
            || (previous["modelsRetained"] == true && previous["checkedAt"] == next["checkedAt"]));
    next["models"] = merged.into();
    if retained {
        next["modelsRetained"] = true.into();
    }
    next
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::snapshots;

    /// `null` takes a field away; an object goes in field by field.
    fn patch(base: &Value, changes: &Value) -> Value {
        let mut out = base.clone();
        let (Some(fields), Some(changes)) = (out.as_object_mut(), changes.as_object()) else {
            return changes.clone();
        };
        for (key, value) in changes {
            if value.is_null() {
                fields.shift_remove(key);
            } else {
                let patched = match fields.get(key) {
                    Some(base) if value.is_object() => patch(base, value),
                    _ => value.clone(),
                };
                fields.insert(key.clone(), patched);
            }
        }
        out
    }

    /// What `mergeProviderSnapshot` made of the same pairs
    /// (`tests/oracle/merge.mjs`).
    #[test]
    fn what_stays_of_the_last_snapshot_is_upstreams() {
        let recorded: Value = serde_json::from_str(include_str!("../tests/fixtures/merge.json"))
            .expect("the recorded answers");
        let cases = recorded["cases"].as_array().expect("cases");
        assert!(cases.len() > 300);
        let mut wrong = Vec::new();
        for case in cases {
            let previous = patch(&recorded["previous"], &case["previous"]);
            let next = patch(&recorded["next"], &case["next"]);
            let mut expected = next.clone();
            for (key, value) in case["differs"].as_object().expect("an object") {
                let fields = expected.as_object_mut().expect("a snapshot");
                if value.is_null() {
                    fields.shift_remove(key);
                } else {
                    fields.insert(key.clone(), value.clone());
                }
            }
            let merged = snapshots(&previous, next);
            if merged != expected {
                wrong.push((case["name"].clone(), merged, expected));
            }
        }
        if let Some((name, merged, expected)) = wrong.first() {
            let names: Vec<&Value> = wrong.iter().map(|(name, ..)| name).collect();
            panic!(
                "{} of {} differ: {names:?}\n\n{name}\n{merged}\ninstead of\n{expected}",
                wrong.len(),
                cases.len()
            );
        }
    }
}
