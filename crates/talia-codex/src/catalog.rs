//! `codexModelCatalog.ts`: what the model manifest says of Codex that Codex
//! does not say itself. Which of its models are old and which one a new thread
//! gets is `talia_claude::provider_catalog`, as for every driver.

use std::cmp::Ordering;
use std::collections::HashSet;

use serde_json::{Value, json};
use talia_claude::provider_catalog::ProviderCatalog;
use talia_claude_cli::executable::compare_versions;

use crate::status::family;

/// Whether `version` starts like a version. Codex names its own as
/// `0.177.0-alpha.1`.
pub(crate) fn at_least(version: &str, least: &str) -> bool {
    regex!(NUMBER, r"^v?[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$");
    let version = version.trim_start_matches('v');
    NUMBER.is_match(version) && compare_versions(version, least) != Ordering::Less
}

/// `codexUpdateRequiredModels`: Codex does not list a model that came out after
/// it.
pub(crate) fn needing_update(
    version: Option<&str>,
    catalog: Option<&ProviderCatalog>,
    models: &[Value],
) -> Vec<Value> {
    let Some(version) = version.filter(|version| at_least(version, "0.0.0-0")) else {
        return Vec::new();
    };
    let listed = models.iter().filter_map(|model| model["slug"].as_str());
    let listed: HashSet<&str> = listed.map(family).collect();
    let known = catalog.into_iter().flat_map(|catalog| &catalog.models);
    known
        .filter(|entry| !entry.legacy && !listed.contains(family(&entry.slug)))
        .filter_map(|entry| {
            let least = entry.adapter["codex"]["minVersion"].as_str()?;
            let least = talia_prims::js::trim(least);
            if at_least(version, least) {
                return None;
            }
            let mut out = json!({ "slug": entry.slug, "name": entry.name });
            if entry.new {
                out["badge"] = "new".into();
            }
            out["minVersion"] = least.into();
            Some(out)
        })
        .collect()
}
