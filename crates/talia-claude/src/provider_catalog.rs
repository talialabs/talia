//! What the manifest says of the models that an agent lists itself
//! (`provider-core/server/ModelCatalog.ts`): which are old and which one a new
//! thread gets.

use serde_json::Value;
use talia_prims::DateTimeUtc;

/// How long after its release a model has the "new" badge.
const NEW_FOR: i64 = 7 * 24 * 60 * 60 * 1000;

/// A model as a manifest names it, whatever the day.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub slug: String,
    pub name: String,
    pub legacy: bool,
    pub released_at: Option<String>,
    pub adapter: Value,
}

/// The models of a driver as a manifest has them.
#[derive(Clone, Debug, Default)]
pub(crate) struct DriverModels {
    pub models: Vec<Entry>,
    pub default_chat: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CatalogModel {
    pub slug: String,
    pub name: String,
    pub legacy: bool,
    /// Released within the last week, and not old.
    pub new: bool,
    /// What the driver makes of it, `null` when the manifest says nothing.
    pub adapter: Value,
}

/// `ProviderCatalog`, as far as it says something of listed models.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderCatalog {
    pub models: Vec<CatalogModel>,
    pub default_chat: Option<String>,
}

impl DriverModels {
    pub(crate) fn at(&self, now: i64) -> ProviderCatalog {
        let models = self.models.iter().map(|entry| {
            let released = entry.released_at.as_deref().and_then(DateTimeUtc::parse);
            let age = released.map(|released| now - released.millis());
            CatalogModel {
                slug: entry.slug.clone(),
                name: entry.name.clone(),
                legacy: entry.legacy,
                new: !entry.legacy && age.is_some_and(|age| (0..NEW_FOR).contains(&age)),
                adapter: entry.adapter.clone(),
            }
        });
        ProviderCatalog {
            models: models.collect(),
            default_chat: self.default_chat.clone(),
        }
    }
}

fn slug(model: &Value) -> &str {
    model["slug"].as_str().unwrap_or_default()
}

fn own(model: &Value) -> bool {
    model["isCustom"] != true
}

/// `applyModelCatalog`: `classifyCatalogModels`, then `applyCatalogDefault`.
/// `family` names the model of the manifest that a listed one belongs to.
pub fn classify(
    models: &mut [Value],
    catalog: Option<&ProviderCatalog>,
    family: impl Fn(&str) -> String,
) {
    for model in models.iter_mut().filter(|model| own(model)) {
        let name = slug(model).to_owned();
        let entry = catalog.and_then(|catalog| {
            let named = |slug: &str| catalog.models.iter().find(|entry| entry.slug == slug);
            named(&name).or_else(|| named(&family(&name)))
        });
        if let Some(model) = model.as_object_mut() {
            match entry.is_some_and(|entry| entry.legacy) {
                true => {
                    model.insert("isLegacy".to_owned(), true.into());
                }
                false => {
                    model.shift_remove("isLegacy");
                }
            }
        }
    }
    let Some(wanted) = catalog.and_then(|catalog| catalog.default_chat.as_deref()) else {
        return;
    };
    let listed = |found: &dyn Fn(&str) -> bool| {
        let mut own = models.iter().filter(|model| own(model));
        own.find(|model| found(slug(model)))
            .map(|model| slug(model).to_owned())
    };
    let exact = listed(&|slug| slug == wanted);
    let Some(default) = exact.or_else(|| listed(&|slug| family(slug) == family(wanted))) else {
        return;
    };
    let previous = models
        .iter()
        .find(|model| model["isDefault"] == true && slug(model) != default);
    let Some(previous) = previous else {
        return;
    };
    let previous_slug = slug(previous).to_owned();
    let moved = previous["aliases"].as_array().cloned().unwrap_or_default();
    for model in models {
        let name = slug(model).to_owned();
        let Some(model) = model.as_object_mut() else {
            continue;
        };
        if name == previous_slug {
            model.shift_remove("isDefault");
            model.shift_remove("aliases");
        } else if name == default {
            let mut aliases = model
                .get("aliases")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for alias in &moved {
                if !aliases.contains(alias) {
                    aliases.push(alias.clone());
                }
            }
            model.insert("isDefault".to_owned(), true.into());
            if !aliases.is_empty() {
                model.insert("aliases".to_owned(), aliases.into());
            }
        }
    }
}
