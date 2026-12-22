//! What an account offers: models, modes and commands (`AntigravityProvider.ts`).
//!
//! Only a session tells. Each one that opens is listened to, and the last
//! answer is kept beside the profile, so that a restart shows it at once.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use talia_acp::js::{Object, head, put, trimmed};
use talia_acp::runtime::choices;

use crate::flavor::catalog_file;
use crate::launch::Instance;

/// The model id that means whatever the account starts with.
pub const DEFAULT_MODEL: &str = "antigravity-default";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// `ServerProviderModel`s.
    pub models: Vec<Value>,
    pub commands: Vec<Value>,
    pub has_auto: bool,
    pub signed_in: Option<bool>,
    /// The way to sign in that this was learnt with.
    pub auth_method: String,
}

type Heard = Box<dyn Fn() + Send + Sync>;

pub struct Catalog {
    file: PathBuf,
    known: Mutex<Known>,
    /// Told of each session that opens.
    heard: Mutex<Option<Heard>>,
}

fn thinking(options: &[Value]) -> Option<&Value> {
    let of = |option: &&Value| option["category"] == "thought_level" && option["type"] == "select";
    options.iter().find(of)
}

/// `acpProviderOptionDescriptors` of the thinking option.
fn descriptor(option: Option<&Value>, is_default: bool) -> Value {
    let Some(option) = option else {
        return json!([]);
    };
    let bounded =
        |key: &str, of: &Value, limit: usize| trimmed(of.get(key)).map(|text| head(text, limit));
    let mut seen = HashSet::new();
    let offered = choices(option).into_iter().filter_map(|choice| {
        let id = choice["value"].as_str().filter(|id| seen.insert(*id))?;
        let mut shown = Object::new();
        shown.insert("id".to_owned(), json!(id));
        let label = bounded("name", choice, 256).unwrap_or_else(|| id.to_owned());
        shown.insert("label".to_owned(), json!(label));
        put(
            &mut shown,
            "description",
            bounded("description", choice, 2048),
        );
        Some(Value::Object(shown))
    });
    let offered: Vec<Value> = offered.collect();
    let id = option["id"].as_str().unwrap_or("");
    let mut shown = Object::new();
    shown.insert("id".to_owned(), json!(id));
    shown.insert(
        "label".to_owned(),
        json!(bounded("name", option, 256).unwrap_or_else(|| id.to_owned())),
    );
    put(
        &mut shown,
        "description",
        bounded("description", option, 2048),
    );
    shown.insert("type".to_owned(), json!("select"));
    shown.insert("options".to_owned(), json!(offered));
    // Another session's level is that thread's choice, not the default.
    put(
        &mut shown,
        "currentValue",
        option.get("currentValue").filter(|_| is_default).cloned(),
    );
    shown.insert("role".to_owned(), json!("reasoning"));
    json!([shown])
}

impl Catalog {
    pub fn open(file: PathBuf, auth_method: &str) -> Self {
        let text = std::fs::read(&file).ok();
        let known: Option<Known> = text.and_then(|text| serde_json::from_slice(&text).ok());
        let known = known.filter(|known| known.auth_method == auth_method);
        let known = known.unwrap_or_else(|| Known {
            auth_method: auth_method.to_owned(),
            ..Known::default()
        });
        Self {
            file,
            known: Mutex::new(known),
            heard: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn known(&self) -> Known {
        self.lock().clone()
    }

    fn change(&self, change: impl FnOnce(&mut Known)) {
        let mut known = self.lock();
        let before = known.clone();
        change(&mut known);
        if *known == before {
            return;
        }
        let text = talia_json::to_string(&*known).unwrap_or_default();
        if let Err(error) = std::fs::write(&self.file, text) {
            tracing::warn!(%error, "could not keep what Antigravity offers");
        }
    }

    /// Has `heard` called whenever a session opens, which shows that somebody
    /// is signed in. The last one that asks is called.
    pub fn on_session(&self, heard: impl Fn() + Send + Sync + 'static) {
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(heard));
    }

    /// The options and modes of an open session. `fresh`: it has the account's
    /// defaults, not a thread's choices. `hears`: it takes recordings.
    pub fn learn(&self, options: &[Value], modes: &[String], hears: bool, fresh: bool) {
        self.take(options, modes, hears, fresh);
        let heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(heard) = &*heard {
            heard();
        }
    }

    fn take(&self, options: &[Value], modes: &[String], hears: bool, fresh: bool) {
        let model = options
            .iter()
            .find(|it| it["id"] == "model" || it["category"] == "model");
        let Some(model) = model.filter(|model| model["type"] == "select") else {
            return;
        };
        let current = model["currentValue"].as_str();
        self.change(|known| {
            known.signed_in = Some(true);
            known.has_auto = modes.iter().any(|mode| mode == "auto");
            let (mut seen, mut names) = (HashSet::new(), HashSet::new());
            let mut models = Vec::new();
            for entry in choices(model) {
                let Some(slug) = entry["value"]
                    .as_str()
                    .filter(|_| trimmed(entry.get("value")).is_some())
                else {
                    continue;
                };
                if !seen.insert(slug) {
                    continue;
                }
                let name = trimmed(entry.get("name"))
                    .and(entry["name"].as_str())
                    .unwrap_or(slug);
                let shown = if names.insert(name) {
                    name.to_owned()
                } else {
                    format!("{name} ({slug})")
                };
                let before = known.models.iter().find(|before| before["slug"] == slug);
                let is_default = if fresh {
                    current == Some(slug)
                } else {
                    before.is_some_and(|before| before["isDefault"] == true)
                };
                let mut entry = json!({"slug": slug, "name": shown, "isCustom": false});
                if is_default {
                    entry["isDefault"] = json!(true);
                    entry["aliases"] = json!([DEFAULT_MODEL]);
                }
                if hears {
                    entry["supportsAudioInput"] = json!(true);
                }
                let known_levels = before.map(|before| before["capabilities"].clone());
                entry["capabilities"] = match known_levels {
                    Some(levels) if !(fresh && current == Some(slug)) => levels,
                    None if current != Some(slug) => json!({"optionDescriptors": []}),
                    _ => json!({"optionDescriptors": descriptor(thinking(options), fresh)}),
                };
                models.push(entry);
            }
            known.models = models;
        });
    }

    /// The levels of the model that is selected now, which only the selected one shows.
    pub fn learn_levels(&self, slug: &str, options: &[Value]) {
        let levels = json!({"optionDescriptors": descriptor(thinking(options), true)});
        self.change(|known| {
            if let Some(model) = known.models.iter_mut().find(|model| model["slug"] == slug) {
                model["capabilities"] = levels;
            }
        });
    }

    /// `nativeCommands`
    pub fn learn_commands(&self, commands: &[Value]) {
        let mut seen = HashSet::new();
        let shown = commands.iter().filter_map(|command| {
            let name = trimmed(command.get("name")).and(command["name"].as_str())?;
            if !seen.insert(name) {
                return None;
            }
            let mut shown = json!({"name": name});
            if let Some(description) = trimmed(command.get("description")) {
                shown["description"] = json!(description);
            }
            if let Some(hint) = trimmed(command["input"].get("hint")) {
                shown["input"] = json!({"hint": hint});
            }
            Some(shown)
        });
        let shown: Vec<Value> = shown.collect();
        self.change(|known| known.commands = shown);
    }

    /// Nothing is offered any more (`clearAccountMetadata`).
    pub fn signed_out(&self) {
        self.change(|known| {
            *known = Known {
                signed_in: Some(false),
                auth_method: std::mem::take(&mut known.auth_method),
                ..Known::default()
            };
        });
    }
}

/// The catalogue of every instance: its sessions, its place in the provider
/// list and its sign-in share one.
#[derive(Default)]
pub struct Catalogs(Mutex<HashMap<(String, String), Arc<Catalog>>>);

impl Catalogs {
    #[must_use]
    pub fn of(&self, id: &str, instance: &Instance) -> Arc<Catalog> {
        // By instance and way to sign in.
        let key = (id.to_owned(), instance.auth_method.clone());
        let mut catalogs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let catalog = catalogs.entry(key).or_insert_with(|| {
            let file = catalog_file(&instance.profile);
            Arc::new(Catalog::open(file, &instance.auth_method))
        });
        Arc::clone(catalog)
    }
}
