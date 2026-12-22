//! What `fx status` and `fx models` say, and the models made of it
//! (`status.ts` and `constants.ts`).

use serde_json::{Value, json};
use talia_acp_registry::snapshot::with_custom;
use talia_prims::js::trim;

/// The app's slug for "Default": the model `fx status` reports, never an fx
/// model id.
pub const DEFAULT: &str = "default";
/// The id of fx's effort option, and of the thread's selection of it.
pub const EFFORT_OPTION: &str = "effort";
pub const DEFAULT_EFFORT: &str = "medium";
pub const FULL_ACCESS_MODE: &str = "full-access";
const DEFAULT_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// A backend of fx's own, in the order its `provider` option lists them.
pub struct BuiltIn {
    pub id: &'static str,
    pub name: &'static str,
    pub login: &'static str,
}

pub const BUILT_IN_BACKENDS: [BuiltIn; 4] = [
    BuiltIn {
        id: "gateway",
        name: "Vercel AI Gateway",
        login: "fx login",
    },
    BuiltIn {
        id: "google",
        name: "Google",
        login: "fx login google",
    },
    BuiltIn {
        id: "codex",
        name: "Codex subscription",
        login: "fx login codex",
    },
    BuiltIn {
        id: "grok",
        name: "Grok subscription",
        login: "fx login grok",
    },
];

/// A model on one fx backend (`gateway`, `google`, `codex`, `grok`, or a
/// configured endpoint's id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub backend: Option<String>,
    pub model: String,
}

/// fx backend ids never contain `:`, so the first one ends the backend.
#[must_use]
pub fn slug(backend: &str, model: &str) -> String {
    format!("{backend}:{model}")
}

/// A slug without a known backend is a model id for the session's current
/// backend.
#[must_use]
pub fn parse_slug(slug: &str, backends: &[&str]) -> Choice {
    match slug.split_once(':') {
        Some((backend, model)) if !backend.is_empty() && backends.contains(&backend) => Choice {
            backend: Some(backend.to_owned()),
            model: model.to_owned(),
        },
        _ => Choice {
            backend: None,
            model: slug.to_owned(),
        },
    }
}

fn filled(value: Option<&str>) -> Option<&str> {
    value.map(trim).filter(|text| !text.is_empty())
}

/// The effort picker of a model; `None` when it has no levels.
fn effort(levels: &[&str]) -> Option<Value> {
    let levels: Vec<&str> = levels.iter().copied().filter(|&id| id != "auto").collect();
    if levels.is_empty() {
        return None;
    }
    let default = match levels.contains(&DEFAULT_EFFORT) {
        true => DEFAULT_EFFORT,
        false => "auto",
    };
    let options: Vec<Value> = std::iter::once("auto")
        .chain(levels)
        .map(|id| {
            let label = match id {
                "auto" => "Auto",
                "none" => "None",
                "minimal" => "Minimal",
                "low" => "Low",
                "medium" => "Medium",
                "high" => "High",
                "xhigh" => "Extra High",
                "max" => "Max",
                other => other,
            };
            let mut option = json!({"id": id, "label": label});
            if id == default {
                option["isDefault"] = json!(true);
            }
            option
        })
        .collect();
    Some(json!({"id": EFFORT_OPTION, "label": "Effort", "type": "select", "options": options}))
}

fn capabilities(efforts: Option<&[String]>) -> Value {
    let efforts: Vec<&str> = match efforts {
        Some(efforts) => efforts.iter().map(String::as_str).collect(),
        None => DEFAULT_EFFORT_LEVELS.to_vec(),
    };
    let descriptors: Vec<Value> = effort(&efforts).into_iter().collect();
    json!({"optionDescriptors": descriptors})
}

/// A model `fx models` lists. `efforts` is `None` from an fx too old to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub efforts: Option<Vec<String>>,
}

/// What `fx status` and `fx models` report for one backend.
#[derive(Debug, Clone)]
pub struct Backend {
    pub id: String,
    pub name: String,
    /// `None` when its status could not be read.
    pub signed_in: Option<bool>,
    pub sign_in_hint: String,
    pub models: Option<Vec<Listed>>,
}

/// `fx status --json`. `auth` names the login method, `missing` when signed
/// out. `model_source` names a backend other than the gateway, by its label
/// for a built-in one and its id for a configured endpoint. fx 0.0.14+ also
/// lists the session modes.
#[derive(Debug, Default)]
pub struct Status {
    pub auth: Option<String>,
    pub auth_help: Option<String>,
    pub model: Option<String>,
    pub model_source: Option<String>,
    pub modes: Vec<String>,
}

/// A field that may be left out, but must be a string where it is there.
fn text(of: &Value, key: &str) -> Option<Option<String>> {
    match of.get(key) {
        None => Some(None),
        Some(value) => value.as_str().map(|text| Some(text.to_owned())),
    }
}

/// `None` when the answer is not of the shape upstream reads.
#[must_use]
pub fn status(answer: &str) -> Option<Status> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    if !answer.is_object() {
        return None;
    }
    let modes = match answer.get("modes") {
        None => Vec::new(),
        Some(modes) => {
            let modes = modes.as_array()?.iter();
            modes
                .map(|mode| Some(mode.get("id")?.as_str()?.to_owned()))
                .collect::<Option<Vec<_>>>()?
        }
    };
    Some(Status {
        auth: text(&answer, "auth")?,
        auth_help: text(&answer, "auth_help")?,
        model: text(&answer, "model")?,
        model_source: text(&answer, "model_source")?,
        modes,
    })
}

impl Status {
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        filled(self.model.as_deref())
    }

    /// The backend the status is about.
    #[must_use]
    pub fn backend(&self) -> String {
        let Some(source) = filled(self.model_source.as_deref()) else {
            return "gateway".to_owned();
        };
        let built_in = BUILT_IN_BACKENDS.iter().find(|it| it.name == source);
        built_in.map_or(source, |it| it.id).to_owned()
    }

    #[must_use]
    pub fn sign_in_help(&self) -> Option<&str> {
        filled(self.auth_help.as_deref())
    }
}

/// Who `auth` says is signed in (`fxAuth`).
#[must_use]
pub fn auth(method: Option<&str>) -> Value {
    match filled(method) {
        None => json!({"status": "unknown"}),
        Some("missing") => json!({"status": "unauthenticated"}),
        Some(method) => json!({"status": "authenticated", "label": method}),
    }
}

/// An entry of `fx models --json`, where a field may also be `null`.
fn entry(entry: &Value) -> Option<(String, Listed)> {
    let id = entry.get("id")?.as_str()?;
    let name = match entry.get("name") {
        None | Some(Value::Null) => None,
        Some(name) => Some(name.as_str()?),
    };
    let efforts = match entry.get("efforts") {
        None | Some(Value::Null) => None,
        Some(efforts) => {
            let efforts = efforts.as_array()?.iter();
            let efforts = efforts.map(|level| level.as_str().map(str::to_owned));
            Some(efforts.collect::<Option<Vec<_>>>()?)
        }
    };
    let id = trim(id).to_owned();
    let listed = Listed {
        name: filled(name).unwrap_or(&id).to_owned(),
        id: id.clone(),
        efforts,
    };
    Some((id, listed))
}

/// `fx models --json`: the ids, each once, with what the entries say of them.
#[must_use]
pub fn listed(answer: &str) -> Option<Vec<Listed>> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let ids: Vec<&str> = answer
        .get("ids")?
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    let entries = match answer.get("models") {
        None | Some(Value::Null) => Vec::new(),
        Some(entries) => {
            let entries = entries.as_array()?.iter();
            entries.map(entry).collect::<Option<Vec<_>>>()?
        }
    };
    let mut found: Vec<Listed> = Vec::new();
    for id in ids.into_iter().filter_map(|id| filled(Some(id))) {
        if found.iter().any(|it| it.id == id) {
            continue;
        }
        let of = entries.iter().rev().find(|(of, _)| of == id);
        found.push(of.map_or_else(
            || Listed {
                id: id.to_owned(),
                name: id.to_owned(),
                efforts: None,
            },
            |(_, listed)| listed.clone(),
        ));
    }
    Some(found)
}

/// The instance's models. "Default" runs what fx would start a new session on
/// in the thread's folder; its label shows the machine-wide choice. The others
/// carry their backend in the slug, and only signed-in backends list any.
#[must_use]
pub fn offered(custom: &[Value], default: Option<&str>, backends: &[Backend]) -> Vec<Value> {
    let plain = capabilities(None);
    let name = default.map_or_else(|| "Default".to_owned(), |it| format!("Default ({it})"));
    let mut models = vec![json!({
        "slug": DEFAULT,
        "name": name,
        "isCustom": false,
        "isDefault": true,
        "capabilities": plain,
    })];
    let signed_in = backends.iter().filter(|it| it.signed_in != Some(false));
    for backend in signed_in {
        for model in backend.models.iter().flatten() {
            models.push(json!({
                "slug": slug(&backend.id, &model.id),
                "name": model.name,
                "subProvider": backend.name,
                "isCustom": false,
                "capabilities": capabilities(model.efforts.as_deref()),
            }));
        }
    }
    with_custom(models, custom, &plain)
}
