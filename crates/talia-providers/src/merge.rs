//! What of the last snapshot survives a new check (`mergeProviderSnapshot` in
//! `ProviderRegistry.ts`), for Claude: a check that did not succeed, or one of
//! a gateway that listed none of its models, keeps the models already offered.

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

pub fn claude(previous: &Value, mut next: Value) -> Value {
    let retain = next["status"] != "ready" || next["modelsIncomplete"] == true;
    let needs_update: Vec<&str> = next["updateRequiredModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["slug"].as_str())
        .collect();
    let retainable: Vec<Value> = models(previous)
        .iter()
        .filter(|model| {
            model["isCustom"] != true
                && !needs_update
                    .iter()
                    .any(|slug| model["slug"].as_str() == Some(*slug))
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

    // One failed check after a ready one is often transient.
    let failed = next["status"] == "error" || next["status"] == "warning";
    let retained = next["enabled"] == true
        && next["installed"] == true
        && failed
        && next["auth"]["status"] != "unauthenticated"
        && !merged.is_empty()
        && (previous["status"] == "ready"
            || (previous["modelsRetained"] == true && previous["checkedAt"] == next["checkedAt"]));
    next["models"] = merged.into();
    if retained {
        next["modelsRetained"] = true.into();
    }
    next
}
