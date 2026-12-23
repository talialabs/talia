//! The models an OpenCode 2 server lists (`openCode2Catalog.ts`, and the
//! catalog half of `status.ts`).

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::{Clock, js, timeout};

use super::api::{Api, Failure};
use crate::catalog::{Price, Release, by_name, mark_legacy, release_line, variant_descriptor};
use crate::process::Env;
use crate::server::probe_timeout;

/// Cold catalogs take seconds; model reads already retry empty catalogs.
const NAMES_TIMEOUT: Duration = Duration::from_secs(3);
/// A settled catalog needs two reads inside the probe's budget, so this stays
/// short.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);
/// A cold 2.2.5 answers 503 to model reads for about a minute.
const ACTIVATION_DEADLINE: Duration = Duration::from_secs(2 * 60);
const ACTIVATION_PAUSE: Duration = Duration::from_secs(1);
const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);
const SETTLE_PAUSE: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    provider: String,
    id: String,
    name: String,
    provider_name: Option<String>,
    variants: Vec<String>,
    family: Option<String>,
    released: Option<i64>,
    deprecated: bool,
    price: Price,
    /// The model OpenCode itself would start a session with.
    default: bool,
}

/// Whether a read may do without the providers' names.
#[derive(Clone, Copy)]
pub(crate) enum Names {
    /// `loadOpenCode2Catalog`: optional decoration, so their read is bounded.
    Optional,
    /// `loadOpenCode2DirectoryCatalog`: missing names would relabel every
    /// model, so a read nothing settles needs them.
    Required,
}

fn listed(model: &Value) -> Result<Listed, Failure> {
    let text = |value: &Value| value.as_str().map(str::to_owned).ok_or(Failure::Unreadable);
    let variants = model["variants"].as_array().map_or(&[][..], Vec::as_slice);
    let cost = model["cost"].as_array().map_or(&[][..], Vec::as_slice);
    let base = cost.iter().find(|cost| cost["tier"].is_null());
    Ok(Listed {
        provider: text(&model["providerID"])?,
        id: text(&model["id"])?,
        name: text(&model["name"])?,
        provider_name: None,
        variants: variants
            .iter()
            .map(|variant| text(&variant["id"]))
            .collect::<Result<_, _>>()?,
        family: model["family"].as_str().map(str::to_owned),
        #[allow(clippy::cast_possible_truncation, reason = "milliseconds")]
        released: model["time"]["released"].as_f64().map(|at| at as i64),
        deprecated: model["status"] == "deprecated",
        price: base.and_then(|cost| cost["input"].as_f64().zip(cost["output"].as_f64())),
        default: false,
    })
}

pub(crate) async fn load(
    api: &Api,
    directory: Option<&str>,
    names: Names,
    clock: &dyn Clock,
) -> Result<Vec<Listed>, Failure> {
    let providers = async {
        let read = api.list("/api/provider", directory);
        match names {
            Names::Optional => {
                let read = timeout(clock, NAMES_TIMEOUT, read).await;
                Ok(read.and_then(Result::ok).unwrap_or_default())
            }
            Names::Required => read.await,
        }
    };
    // OpenCode's own pick (the configured default, else its fallback).
    let default = async {
        let read = api.read("/api/model/default", directory);
        let read = timeout(clock, DEFAULT_TIMEOUT, read).await;
        Ok(read.and_then(Result::ok).unwrap_or_default())
    };
    let (models, providers, default) =
        tokio::try_join!(api.list("/api/model", directory), providers, default)?;
    joined(&models, &providers, &default)
}

/// The listed models with their providers' names and OpenCode's pick.
fn joined(models: &[Value], providers: &[Value], default: &Value) -> Result<Vec<Listed>, Failure> {
    models
        .iter()
        .map(|model| {
            let mut found = listed(model)?;
            found.provider_name = providers
                .iter()
                .find(|provider| provider["id"] == found.provider.as_str())
                .and_then(|provider| provider["name"].as_str())
                .filter(|name| !name.is_empty())
                .map(str::to_owned);
            found.default = default["providerID"] == found.provider.as_str()
                && default["id"] == found.id.as_str();
            Ok(found)
        })
        .collect()
}

/// `openCode2ProviderModels`, without the models the user added.
pub(crate) fn provider_models(listed: &[Listed]) -> Vec<Value> {
    // OpenCode lists newest first and falls back to its first model, so without
    // its answer the listed order beats the sort by name.
    let default = listed.iter().position(|model| model.default).unwrap_or(0);
    let entries = listed.iter().enumerate().map(|(at, model)| {
        let mut out = json!({
            "slug": format!("{}/{}", model.provider, model.id),
            "name": model.name,
        });
        let named = model.provider_name.as_deref().map(js::trim);
        let label = named
            .filter(|name| !name.is_empty())
            .unwrap_or(&model.provider);
        if js::to_lower_case(label) != "opencode" {
            out["subProvider"] = label.into();
        }
        out["isCustom"] = false.into();
        if at == default {
            out["isDefault"] = true.into();
        }
        let variants: Vec<&str> = model.variants.iter().map(String::as_str).collect();
        let descriptors: Vec<Value> = variant_descriptor(&model.provider, &variants)
            .into_iter()
            .collect();
        out["capabilities"] = json!({ "optionDescriptors": descriptors });
        let family = model.family.as_deref().filter(|family| !family.is_empty());
        Release {
            model: out,
            family: family.map(|family| format!("{}/{family}", model.provider)),
            released: model.released,
            deprecated: model.deprecated,
            line: release_line(&model.id),
            price: model.price,
        }
    });
    by_name(mark_legacy(entries.collect()))
}

/// What two reads of a catalog are compared by; `None` for an empty one.
pub(crate) fn fingerprint(models: &[Listed]) -> Option<String> {
    let mut lines: Vec<String> = models
        .iter()
        .map(|model| {
            let mut model = model.clone();
            model.variants.sort();
            format!("{model:?}")
        })
        .collect();
    lines.sort();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The reads of one catalog.
pub(crate) struct Source<'a> {
    pub api: &'a Api,
    pub directory: Option<&'a str>,
    pub names: Names,
    pub env: &'a Env,
    pub clock: &'a dyn Clock,
}

impl Source<'_> {
    pub async fn read(&self) -> Result<Vec<Listed>, Failure> {
        load(self.api, self.directory, self.names, self.clock).await
    }

    /// Reads until two agree (`settleOpenCode2Catalog`): a cold server can list
    /// a partial catalog.
    async fn agreeing(
        &self,
        first: Option<&[Listed]>,
        seen: &Mutex<Vec<Listed>>,
    ) -> Result<Vec<Listed>, Failure> {
        let mut previous = first.and_then(fingerprint);
        if first.is_some() {
            self.clock.sleep(SETTLE_PAUSE).await;
        }
        loop {
            let models = self.read().await?;
            if !models.is_empty() {
                models.clone_into(&mut seen.lock().unwrap_or_else(PoisonError::into_inner));
            }
            let found = fingerprint(&models);
            if found.is_some() && found == previous {
                return Ok(models);
            }
            previous = found;
            self.clock.sleep(SETTLE_PAUSE).await;
        }
    }

    /// `readSettledOpenCode2Catalog`: `None` when the reads fail or never agree,
    /// so a partial catalog never passes for a settled one.
    pub async fn settled(&self) -> Option<Vec<Listed>> {
        let limit = probe_timeout(SETTLE_TIMEOUT, self.env);
        let seen = Mutex::default();
        let settled = timeout(self.clock, limit, self.agreeing(None, &seen));
        settled.await.and_then(Result::ok)
    }

    /// The first read, waiting out a location that activates its plugins.
    async fn activated(&self) -> Result<Vec<Listed>, Failure> {
        loop {
            match self.read().await {
                Err(failure) if failure.activating_plugins() => {
                    self.clock.sleep(ACTIVATION_PAUSE).await;
                }
                read => return read,
            }
        }
    }
}

/// `makeOpenCode2ModelLoader`: a settled catalog where one can be had, and what
/// was last listed rather than nothing.
#[derive(Default)]
pub(crate) struct Loader {
    last: Mutex<Vec<Listed>>,
}

impl Loader {
    pub async fn load(&self, source: &Source<'_>) -> Result<Vec<Listed>, Failure> {
        let latest = Mutex::new(Vec::new());
        let note = |models: &[Listed]| {
            if !models.is_empty() {
                models.clone_into(&mut latest.lock().unwrap_or_else(PoisonError::into_inner));
            }
        };
        // The first read can include a cold start, so only settling shares the
        // short budget.
        let first = timeout(source.clock, ACTIVATION_DEADLINE, source.activated()).await;
        let loaded = match first {
            None => Ok(None),
            Some(Err(failure)) => Err(failure),
            Some(Ok(first)) => {
                note(&first);
                let limit = probe_timeout(SETTLE_TIMEOUT, source.env);
                let settled = source.agreeing(Some(&first), &latest);
                timeout(source.clock, limit, settled).await.transpose()
            }
        };
        let latest = latest.into_inner().unwrap_or_else(PoisonError::into_inner);
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(_) if !latest.is_empty() => Some(latest.clone()),
            Err(failure) => return Err(failure),
        };
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        // Fresh progress may still be partial, but what a warm cache holds must
        // not freeze a slow catalog.
        match loaded {
            Some(loaded) => *last = loaded,
            None if !latest.is_empty() => *last = latest,
            None => {}
        }
        Ok(last.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::with_custom;

    /// Against what upstream makes of the same answers (`tests/oracle`).
    #[test]
    fn upstream_lists_the_same() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/catalog2.json"))
                .expect("generated");
        let items = |value: &Value| value.as_array().expect("a list").clone();
        for case in items(&fixture["models"]) {
            let found = joined(
                &items(&case["models"]),
                &items(&case["providers"]),
                &case["default"],
            )
            .expect("readable");
            let custom = items(&case["custom"]);
            let found = Value::Array(with_custom(provider_models(&found), &custom));
            assert_eq!(
                talia_json::stringify(&found),
                talia_json::stringify(&case["expected"]),
                "default {} custom {}",
                case["default"],
                case["custom"]
            );
        }
    }
}
