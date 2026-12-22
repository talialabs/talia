//! What is known about Codex without asking it (`codexModelCatalog.ts` and
//! `providerCompatibility.ts`), from the manifest upstream ships, in
//! `data/catalog.json`. Upstream also fetches a newer manifest; this server
//! does not.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Value, json};
use talia_claude_cli::executable::compare_versions;

use crate::status::family;

#[derive(Deserialize)]
struct Manifest {
    compatibility: Compatibility,
    default: String,
    models: Vec<Model>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Compatibility {
    recommended_version: Option<String>,
    recommended_range: Option<String>,
    ranges: Vec<Range>,
}

#[derive(Deserialize)]
struct Range {
    /// Bounds with spaces between them, `>=x.y.z` and `<x.y.z`.
    range: String,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    slug: String,
    name: String,
    status: String,
    badge: Option<String>,
    min_version: Option<String>,
}

static MANIFEST: LazyLock<Manifest> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/catalog.json"))
        .expect("the embedded manifest is generated and tested")
});

/// Whether `version` starts like a version. Codex names its own as
/// `0.177.0-alpha.1`.
pub(crate) fn at_least(version: &str, least: &str) -> bool {
    regex!(NUMBER, r"^v?[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$");
    let version = version.trim_start_matches('v');
    NUMBER.is_match(version) && compare_versions(version, least) != Ordering::Less
}

fn within(version: &str, range: &str) -> bool {
    range.split_whitespace().all(|bound| {
        if let Some(least) = bound.strip_prefix(">=") {
            compare_versions(version, least) != Ordering::Less
        } else {
            let below = bound.strip_prefix('<');
            below.is_some_and(|below| compare_versions(version, below) == Ordering::Less)
        }
    })
}

/// `resolveProviderCompatibility`. A prerelease is not rated.
pub(crate) fn compatibility(version: Option<&str>) -> Value {
    regex!(STABLE, r"^[0-9]+\.[0-9]+\.[0-9]+$");
    let known = &MANIFEST.compatibility;
    let version = version.map(|version| version.trim_start_matches('v'));
    let version = version.filter(|version| STABLE.is_match(version));
    let range = version.and_then(|version| {
        let mut ranges = known.ranges.iter();
        ranges.find(|range| within(version, &range.range))
    });
    let status = range.map_or("unknown", |range| range.status.as_str());
    let message = match status {
        "broken" => {
            Some("This provider version is known to be incompatible with this T3 Code release.")
        }
        "unsupported" => {
            Some("This provider version is outside the supported range for this T3 Code release.")
        }
        "graceful" => {
            Some("This provider version has limited compatibility with this T3 Code release.")
        }
        _ => None,
    };
    let use_this = known.recommended_version.as_ref();
    let use_this = use_this.or(known.recommended_range.as_ref());
    let message = message.map(|message| match use_this {
        Some(version) => format!("{message} Use {version}."),
        None => message.to_owned(),
    });
    json!({
        "status": status,
        "message": message,
        "recommendedVersion": known.recommended_version,
        "recommendedRange": known.recommended_range,
    })
}

/// `applyModelCatalog`: which models are old, and which one a new thread gets.
pub(crate) fn classify(models: &mut [Value]) {
    let slug = |model: &Value| model["slug"].as_str().unwrap_or_default().to_owned();
    for model in models.iter_mut().filter(|it| it["isCustom"] != true) {
        let slug = slug(model);
        let named = |slug: &str| MANIFEST.models.iter().find(|entry| entry.slug == slug);
        let entry = named(&slug).or_else(|| named(family(&slug)));
        if entry.is_some_and(|entry| entry.status == "legacy") {
            model["isLegacy"] = true.into();
        }
    }
    let own = || models.iter().filter(|it| it["isCustom"] != true).map(slug);
    let wanted = MANIFEST.default.as_str();
    let default = own().find(|slug| slug == wanted);
    let default = default.or_else(|| own().find(|slug| family(slug) == family(wanted)));
    let has_other = |default: &String| {
        let mut others = models.iter();
        others.any(|it| it["isDefault"] == true && slug(it) != *default)
    };
    let Some(default) = default.filter(has_other) else {
        return;
    };
    for model in models {
        let is_it = slug(model) == default;
        if let Some(model) = model.as_object_mut() {
            if is_it {
                model.insert("isDefault".into(), true.into());
            } else {
                model.shift_remove("isDefault");
            }
        }
    }
}

/// `codexUpdateRequiredModels`: Codex does not list a model that came out after
/// it.
pub(crate) fn needing_update(version: Option<&str>, models: &[Value]) -> Vec<Value> {
    let Some(version) = version.filter(|version| at_least(version, "0.0.0-0")) else {
        return Vec::new();
    };
    let listed = models.iter().filter_map(|model| model["slug"].as_str());
    let listed: HashSet<&str> = listed.map(family).collect();
    let current = MANIFEST.models.iter().filter(|it| it.status == "current");
    current
        .filter(|entry| !listed.contains(family(&entry.slug)))
        .filter_map(|entry| {
            let least = entry.min_version.as_deref()?;
            if at_least(version, least) {
                return None;
            }
            let mut out = json!({ "slug": entry.slug, "name": entry.name });
            if let Some(badge) = &entry.badge {
                out["badge"] = badge.as_str().into();
            }
            out["minVersion"] = least.into();
            Some(out)
        })
        .collect()
}
