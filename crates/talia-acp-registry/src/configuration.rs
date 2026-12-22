//! What an agent says it offers, in the app's form: models, the options beside
//! them, slash commands, skills and ways to sign in (`sessionConfig.ts` and the
//! normalisers of `probe.ts`).
//!
//! JavaScript counts and cuts text in UTF-16 units, so this does too.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use talia_prims::js::{encode_uri_component, slice, to_lower_case, trim, utf16_len};

const MAX_ID: i64 = 128;
const MAX_NAME: i64 = 160;
const MAX_DESCRIPTION: i64 = 1_024;
const MAX_COMMAND_LINE: usize = 2_048;
const MAX_AUTH_METHODS: usize = 32;
const MAX_DESCRIPTORS: usize = 16;
const MAX_CHOICES: usize = 64;
const MAX_TEXT: i64 = 256;

/// The id of the option that lists an agent's session modes.
pub const SESSION_MODE_OPTION: &str = "_t3/session-mode";
/// The id of a choice whose value is empty.
const EMPTY_VALUE: &str = "_t3/empty";

/// `value.trim().slice(0, max)`
pub(crate) fn bounded(value: &str, max: i64) -> String {
    slice(trim(value), 0, Some(max)).into_owned()
}

/// The text as it is, if it is one that can serve as an id.
pub(crate) fn opaque(value: &str, max: i64) -> Option<&str> {
    let fits = !value.is_empty() && value == trim(value) && utf16_len(value) as i64 <= max;
    fits.then_some(value)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

/// The session's modes, when the agent has any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Modes {
    pub current: String,
    pub modes: Vec<Mode>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mode {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

/// `parseSessionModeState`: `answer` is what opened the session.
#[must_use]
pub fn modes(answer: &Value) -> Option<Modes> {
    let declared = answer["modes"].is_object().then(|| {
        let listed = answer["modes"]["availableModes"].as_array();
        let listed = listed.cloned().unwrap_or_default();
        (text(&answer["modes"], "currentModeId").to_owned(), listed)
    });
    let (current, listed) = declared.or_else(|| {
        let option = options(answer)
            .iter()
            .find(|option| option["category"] == "mode" && option["type"] == "select")?;
        let listed = choices(option).map(|choice| {
            json!({
                "id": choice["value"],
                "name": choice["name"],
                "description": choice["description"],
            })
        });
        Some((
            text(option, "currentValue").to_owned(),
            listed.collect::<Vec<_>>(),
        ))
    })?;
    let current = trim(&current).to_owned();
    if current.is_empty() {
        return None;
    }
    let modes: Vec<Mode> = listed
        .iter()
        .filter_map(|mode| {
            let id = trim(text(mode, "id"));
            let name = trim(text(mode, "name"));
            let description = trim(text(mode, "description"));
            (!id.is_empty() && !name.is_empty()).then(|| Mode {
                id: id.to_owned(),
                name: name.to_owned(),
                description: (!description.is_empty()).then(|| description.to_owned()),
            })
        })
        .collect();
    (!modes.is_empty()).then_some(Modes { current, modes })
}

/// The `configOptions` of an answer or an update.
#[must_use]
pub fn options(answer: &Value) -> &[Value] {
    answer["configOptions"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

/// The values a select offers, groups flattened (`flattenSelectChoices`).
fn choices(option: &Value) -> impl Iterator<Item = &Value> {
    let entries = option["options"].as_array().into_iter().flatten();
    entries.flat_map(|entry| match entry["options"].as_array() {
        Some(group) if entry.get("value").is_none() => group.iter().collect::<Vec<_>>(),
        _ => vec![entry],
    })
}

/// `acpChoiceId`
fn choice_id(value: &str) -> Option<String> {
    let literal = format!("{:_<257}", format!("{EMPTY_VALUE}/"));
    match value {
        "" => Some(EMPTY_VALUE.to_owned()),
        EMPTY_VALUE => Some(literal),
        value => opaque(value, MAX_TEXT).map(str::to_owned),
    }
}

fn is_thought_level(option: &Value) -> bool {
    option["category"] == "thought_level"
        || (option["category"] == "thinking" && option["type"] == "select")
}

/// `selectChoices`
fn select_choices<'a>(
    candidates: impl Iterator<Item = &'a Value>,
    current: Option<&str>,
) -> Vec<Value> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Value> = Vec::new();
    for candidate in candidates {
        let Some(id) = choice_id(text(candidate, "value")) else {
            continue;
        };
        if seen.contains(&id) {
            continue;
        }
        if out.len() >= MAX_CHOICES && current != Some(id.as_str()) {
            continue;
        }
        seen.insert(id.clone());
        let name = bounded(text(candidate, "name"), MAX_TEXT);
        let value = text(candidate, "value");
        let label = [name.as_str(), value, id.as_str()]
            .into_iter()
            .find(|it| !it.is_empty())
            .unwrap_or_default()
            .to_owned();
        let mut choice = Map::new();
        choice.insert("id".to_owned(), json!(id));
        choice.insert("label".to_owned(), json!(label));
        let description = bounded(text(candidate, "description"), MAX_DESCRIPTION);
        if !description.is_empty() {
            choice.insert("description".to_owned(), json!(description));
        }
        out.push(Value::Object(choice));
        if out.len() >= MAX_CHOICES && current.is_none_or(|current| seen.contains(current)) {
            break;
        }
    }
    out
}

fn capped_ids(choices: &[Value]) -> Vec<&str> {
    let first = choices.iter().take(MAX_CHOICES);
    first.filter_map(|choice| choice["id"].as_str()).collect()
}

/// `acpProviderOptionDescriptors`
#[must_use]
pub fn descriptors(config: &[Value], modes: Option<&Modes>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut mirrored: Vec<HashSet<String>> = Vec::new();
    let mut has_mode_category = false;
    for option in config {
        if option["category"] == "model" || option["category"] == "collaboration_mode" {
            continue;
        }
        let Some(id) = opaque(text(option, "id"), MAX_TEXT) else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let label = bounded(text(option, "name"), MAX_TEXT);
        let description = bounded(text(option, "description"), MAX_DESCRIPTION);
        let mut descriptor = Map::new();
        descriptor.insert("id".to_owned(), json!(id));
        let label = if label.is_empty() { id } else { &label };
        descriptor.insert("label".to_owned(), json!(label));
        if !description.is_empty() {
            descriptor.insert("description".to_owned(), json!(description));
        }
        let is_mode = option["category"] == "mode";
        if option["type"] == "boolean" {
            has_mode_category |= is_mode;
            descriptor.insert("type".to_owned(), json!("boolean"));
            if let Some(current) = option.get("currentValue") {
                descriptor.insert("currentValue".to_owned(), current.clone());
            }
            if is_mode {
                descriptor.insert("role".to_owned(), json!("mode"));
            }
            out.push(Value::Object(descriptor));
            if out.len() == MAX_DESCRIPTORS {
                return out;
            }
            continue;
        }
        let current = option["currentValue"].as_str().and_then(choice_id);
        let offered = select_choices(choices(option), current.as_deref());
        if offered.is_empty() {
            seen.remove(id);
            continue;
        }
        has_mode_category |= is_mode;
        let thought = is_thought_level(option);
        if thought {
            let ids = capped_ids(&offered).into_iter().map(str::to_owned);
            mirrored.push(ids.collect());
        }
        let shown = current.filter(|current| {
            !current.is_empty() && offered.iter().any(|choice| choice["id"] == *current)
        });
        descriptor.insert("type".to_owned(), json!("select"));
        descriptor.insert("options".to_owned(), Value::Array(offered));
        if let Some(current) = shown {
            descriptor.insert("currentValue".to_owned(), json!(current));
        }
        if thought {
            descriptor.insert("role".to_owned(), json!("reasoning"));
        } else if is_mode {
            descriptor.insert("role".to_owned(), json!("mode"));
        }
        out.push(Value::Object(descriptor));
        if out.len() == MAX_DESCRIPTORS {
            return out;
        }
    }

    if let Some(state) = modes.filter(|_| !has_mode_category) {
        let current = choice_id(&state.current);
        let listed: Vec<Value> = state
            .modes
            .iter()
            .map(|mode| json!({"value": mode.id, "name": mode.name, "description": mode.description}))
            .collect();
        let offered = select_choices(listed.iter(), current.as_deref());
        let ids = capped_ids(&offered);
        let duplicate = mirrored
            .iter()
            .any(|known| known.len() == ids.len() && ids.iter().all(|id| known.contains(*id)));
        if offered.len() > 1 && !duplicate && !seen.contains(SESSION_MODE_OPTION) {
            let shown = current.filter(|current| {
                !current.is_empty() && offered.iter().any(|choice| choice["id"] == *current)
            });
            let mut descriptor = Map::new();
            descriptor.insert("id".to_owned(), json!(SESSION_MODE_OPTION));
            descriptor.insert("label".to_owned(), json!("Mode"));
            descriptor.insert(
                "description".to_owned(),
                json!("Session mode advertised by the ACP agent."),
            );
            descriptor.insert("type".to_owned(), json!("select"));
            descriptor.insert("options".to_owned(), Value::Array(offered));
            if let Some(current) = shown {
                descriptor.insert("currentValue".to_owned(), json!(current));
            }
            descriptor.insert("role".to_owned(), json!("mode"));
            out.push(Value::Object(descriptor));
        }
    }
    out.truncate(MAX_DESCRIPTORS);
    out
}

/// A model the agent offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// The reasoning control advertised for this model: `None` says nothing,
    /// `Some(None)` that it has none.
    pub reasoning: Option<Option<Value>>,
}

/// `AcpRegistryLiveConfiguration`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Configuration {
    pub models: Vec<Model>,
    pub current: Option<String>,
    pub options: Vec<Value>,
    /// The options that describe only the current model.
    pub model_option_ids: Vec<String>,
    /// The models are the choices of a select option.
    pub from_select: bool,
}

fn model_select(config: &[Value]) -> Option<&Value> {
    config.iter().find(|option| {
        option["category"] == "model"
            && option["type"] == "select"
            && !trim(text(option, "id")).is_empty()
    })
}

/// `advertisedReasoningEffort`
fn advertised_reasoning(option: Option<&Value>, meta: &Value) -> Option<Option<Value>> {
    let option = option.filter(|option| option["type"] == "select")?;
    if !meta.is_object() {
        return None;
    }
    if meta["supportsReasoningEffort"] == false {
        return Some(None);
    }
    let levels = meta["reasoningEfforts"].as_array()?;
    let levels: Vec<Value> = levels
        .iter()
        .filter_map(|level| {
            let value = level["value"].as_str()?;
            let name = level["label"].as_str().unwrap_or(value);
            Some(json!({"value": value, "name": name}))
        })
        .collect();
    let mut own = option.as_object()?.clone();
    own.insert("options".to_owned(), Value::Array(levels));
    match meta["reasoningEffort"].as_str() {
        Some(current) => own.insert("currentValue".to_owned(), json!(current)),
        None => own.shift_remove("currentValue"),
    };
    let described = descriptors(&[Value::Object(own)], None);
    Some(described.into_iter().next())
}

/// `normalizeAcpRegistryLiveConfiguration`: `models` is the session's `models`.
#[must_use]
pub fn configuration(
    config: &[Value],
    modes: Option<&Modes>,
    models: Option<&Value>,
) -> Configuration {
    let select = model_select(config);
    let listed = models.and_then(|models| models["availableModels"].as_array());
    let (current, candidates): (Option<&str>, Vec<(&str, &str)>) = match select {
        Some(option) => (
            option["currentValue"].as_str(),
            choices(option)
                .map(|choice| (text(choice, "value"), text(choice, "name")))
                .collect(),
        ),
        None => (
            models.and_then(|models| models["currentModelId"].as_str()),
            listed
                .into_iter()
                .flatten()
                .map(|model| (text(model, "modelId"), text(model, "name")))
                .collect(),
        ),
    };
    let current = current.and_then(|current| opaque(current, MAX_ID));
    let effort = config
        .iter()
        .find(|option| option["category"] == "thought_level")
        .or_else(|| config.iter().find(|option| is_thought_level(option)));
    let mut seen: HashSet<&str> = HashSet::new();
    let models: Vec<Model> = candidates
        .into_iter()
        .filter_map(|(id, name)| {
            let id = opaque(id, MAX_ID)?;
            if !seen.insert(id) {
                return None;
            }
            let name = bounded(name, MAX_NAME);
            let meta = listed
                .into_iter()
                .flatten()
                .find(|model| model["modelId"] == id)
                .map_or(&Value::Null, |model| &model["_meta"]);
            Some(Model {
                id: id.to_owned(),
                name: if name.is_empty() { id.to_owned() } else { name },
                reasoning: advertised_reasoning(effort, meta),
            })
        })
        .collect();
    let described = descriptors(config, modes);
    let per_model: HashSet<&str> = config
        .iter()
        .filter(|option| is_thought_level(option) || option["category"] == "model_config")
        .filter_map(|option| option["id"].as_str())
        .collect();
    let model_option_ids = described
        .iter()
        .filter_map(|descriptor| descriptor["id"].as_str())
        .filter(|id| per_model.contains(id))
        .map(str::to_owned)
        .collect();
    Configuration {
        current: current
            .filter(|current| models.iter().any(|model| model.id == *current))
            .map(str::to_owned),
        models,
        options: described,
        model_option_ids,
        from_select: select.is_some(),
    }
}

/// `normalizeAcpRegistryCommands`: the slash commands and the skills.
#[must_use]
pub fn commands(list: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let mut seen: HashSet<String> = HashSet::new();
    let mut slash = Vec::new();
    let mut skills = Vec::new();
    for command in list {
        let Some(name) = opaque(text(command, "name"), MAX_ID) else {
            continue;
        };
        if !seen.insert(to_lower_case(name)) {
            continue;
        }
        let description = bounded(text(command, "description"), MAX_DESCRIPTION);
        let hint = bounded(text(&command["input"], "hint"), MAX_DESCRIPTION);
        let dollar = name.starts_with('$');
        let mut entry = Map::new();
        if dollar || command["_meta"]["cognition.ai/category"] == "Skills" {
            let skill = match dollar {
                true => opaque(&name[1..], MAX_ID),
                false => Some(name),
            };
            let Some(skill) = skill else {
                continue;
            };
            let Ok(encoded) = encode_uri_component(skill) else {
                continue;
            };
            entry.insert("name".to_owned(), json!(skill));
            if !description.is_empty() {
                entry.insert("description".to_owned(), json!(description));
            }
            entry.insert("path".to_owned(), json!(format!("acp://skill/{encoded}")));
            entry.insert("scope".to_owned(), json!("agent"));
            entry.insert("enabled".to_owned(), json!(true));
            skills.push(Value::Object(entry));
        } else {
            entry.insert("name".to_owned(), json!(name));
            if !description.is_empty() {
                entry.insert("description".to_owned(), json!(description));
            }
            if !hint.is_empty() {
                entry.insert("input".to_owned(), json!({"hint": hint}));
            }
            slash.push(Value::Object(entry));
        }
    }
    (slash, skills)
}

/// A token as a shell reads it back.
fn shell_token(token: &str) -> String {
    let safe = !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if safe {
        token.to_owned()
    } else {
        format!("'{}'", token.replace('\'', "'\\''"))
    }
}

/// `normalizeAcpRegistryAuthMethods`: `spawn` is the agent's command and its
/// arguments, for the command of a sign-in in a terminal.
#[must_use]
pub fn auth_methods(methods: &[Value], spawn: Option<(&str, &[String])>) -> Vec<Value> {
    let mut out = Vec::new();
    for method in methods {
        let Some(id) = opaque(text(method, "id"), MAX_ID) else {
            continue;
        };
        let kind = method["type"].as_str().unwrap_or("agent");
        let mut entry = Map::new();
        entry.insert("id".to_owned(), json!(id));
        let name = bounded(text(method, "name"), MAX_NAME);
        entry.insert(
            "name".to_owned(),
            json!(if name.is_empty() { id } else { &name }),
        );
        let description = bounded(text(method, "description"), MAX_DESCRIPTION);
        entry.insert(
            "description".to_owned(),
            match description.is_empty() {
                true => Value::Null,
                false => json!(description),
            },
        );
        entry.insert("type".to_owned(), json!(kind));
        if let Some((command, args)) = spawn
            && method["type"] == "terminal"
            && let Some(line) = terminal_command(method, command, args)
        {
            entry.insert("command".to_owned(), json!(line));
        }
        if kind == "env_var" {
            let names: Vec<&str> = method["vars"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|variable| opaque(text(variable, "name"), MAX_ID))
                .take(16)
                .collect();
            if !names.is_empty() {
                entry.insert("envVarNames".to_owned(), json!(names));
            }
            if let Some(link) = method["link"].as_str().and_then(web_url) {
                entry.insert("link".to_owned(), json!(link));
            }
        }
        out.push(Value::Object(entry));
        if out.len() == MAX_AUTH_METHODS {
            break;
        }
    }
    out
}

fn terminal_command(method: &Value, command: &str, args: &[String]) -> Option<String> {
    let mut words: Vec<String> = method["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| format!("{name}={}", shell_token(value.as_str().unwrap_or(""))))
        .collect();
    words.push(shell_token(command));
    words.extend(args.iter().map(|arg| shell_token(arg)));
    let more = method["args"].as_array().into_iter().flatten();
    words.extend(more.filter_map(Value::as_str).map(shell_token));
    let line = words.join(" ");
    (utf16_len(&line) <= MAX_COMMAND_LINE).then_some(line)
}

/// `normalizeAcpRegistryWebUrl`
pub(crate) fn web_url(value: &str) -> Option<String> {
    if utf16_len(value) > 2_048 {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.into())
}
