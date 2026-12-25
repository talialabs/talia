//! One message to several models at once: which models are chosen, what each of them is sent, and
//! why one of them takes none. The web app's `toggleModel`, `multipleModelSendBlock`,
//! `resolveMultipleModelTargets`, `getComposerProviderState`, `getAntigravitySendBlockReason`,
//! `trimMessageText` and `draftSupportedRuntimeModes`.

use serde_json::{Value, json};

use crate::catalog::MODES;
use crate::js;
use crate::model_list::ANTIGRAVITY_DEFAULT;
use crate::wire::{ModelSelection, OptionValue};

/// What a message of attachments alone says to a new thread (`ATTACHMENT_ONLY_BOOTSTRAP_PROMPT`).
const ATTACHMENTS_ONLY: &str = "[User attached one or more files without additional text. Respond \
                                using the conversation context and the attached files.]";
/// Drivers that find their models while they run: a chosen one can be missing for a while.
const FOUND_WHILE_RUNNING: [&str; 6] = [
    "codex",
    "opencode",
    "antigravity",
    "cursor",
    "pi",
    "acpRegistry",
];

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn provider<'a>(config: &'a Value, instance: &str) -> Option<&'a Value> {
    let mut providers = list(config, "providers").iter();
    providers.find(|one| one["instanceId"] == instance)
}

/// Whether the server makes the folder of each thread itself, which several threads at once need.
#[must_use]
pub fn offered(config: &Value) -> bool {
    config["environment"]["capabilities"]["requiredWorktreeBootstrap"] == json!(true)
}

fn same(one: &ModelSelection, other: &ModelSelection) -> bool {
    one.instance_id == other.instance_id && one.model == other.model
}

/// What a second press leaves: several models, or one to take as the only one.
#[derive(Clone, Debug, PartialEq)]
pub enum Toggled {
    Several(Vec<ModelSelection>),
    One(ModelSelection),
}

/// Adds a model to the chosen ones or takes it away. `several` is what is chosen while there is
/// more than one choice, `one` the single model.
#[must_use]
pub fn toggle(
    several: Option<&[ModelSelection]>,
    one: &ModelSelection,
    instance: &str,
    model: &str,
) -> Toggled {
    let mut next = several.map_or_else(|| vec![one.clone()], <[_]>::to_vec);
    let pressed = ModelSelection {
        instance_id: instance.to_owned(),
        model: model.to_owned(),
        options: Vec::new(),
    };
    if next.iter().any(|chosen| same(chosen, &pressed)) {
        next.retain(|chosen| !same(chosen, &pressed));
    } else {
        next.push(pressed);
    }
    if next.len() > 1 {
        Toggled::Several(next)
    } else {
        Toggled::One(next.pop().unwrap_or_else(|| one.clone()))
    }
}

/// The models a press sends to: the one that the field's options are of goes with them.
#[must_use]
pub fn submitted(several: &[ModelSelection], one: Option<&ModelSelection>) -> Vec<ModelSelection> {
    let with = |chosen: &ModelSelection| match one {
        Some(one) if same(one, chosen) => one.clone(),
        _ => chosen.clone(),
    };
    several.iter().map(with).collect()
}

/// The words on the model button.
#[must_use]
pub fn label(names: &[&str]) -> String {
    match names {
        [] => "Choose models".to_owned(),
        [first, second, rest @ ..] if !rest.is_empty() => {
            format!("{first}, {second}, {} more", rest.len())
        }
        _ => names.join(", "),
    }
}

/// The access modes a send to these models can have, and which of them `wanted` becomes. Each
/// thread's own provider narrows it, so it is what any of them takes.
#[must_use]
pub fn access(
    config: &Value,
    several: &[ModelSelection],
    wanted: &'static str,
) -> (Vec<&'static str>, &'static str) {
    let taken: Vec<Vec<&str>> = several
        .iter()
        .map(|chosen| {
            let provider = provider(config, &chosen.instance_id);
            let modes = provider.map_or(&[][..], |one| list(one, "supportedRuntimeModes"));
            modes.iter().filter_map(Value::as_str).collect()
        })
        .collect();
    // A provider that reports no modes supports them all.
    let all = taken.is_empty() || taken.iter().any(Vec::is_empty);
    let modes = MODES.iter().map(|(mode, _)| *mode);
    let modes: Vec<&'static str> = modes
        .filter(|mode| all || taken.iter().any(|one| one.contains(mode)))
        .collect();
    let mode = if modes.contains(&wanted) {
        wanted
    } else {
        modes.first().copied().unwrap_or(wanted)
    };
    (modes, mode)
}

fn space(one: char) -> bool {
    js::is_space(u32::from(one))
}

/// Whether the text is a command: `/name`, with no second slash in the name.
fn command(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    let name = rest.find(|one| space(one) || one == '/');
    match name {
        Some(end) => end > 0 && !rest[end..].starts_with('/'),
        None => !rest.is_empty(),
    }
}

/// Before further lines the first line's indentation belongs to them, so only blank lines go from
/// the start; a command is never indented (`trimMessageText`).
pub(crate) fn trim_message(text: &str) -> &str {
    let lead = text.len() - text.trim_start_matches(space).len();
    let blank = text[..lead].rfind('\n').map_or(0, |end| end + 1);
    let trimmed = text[blank..].trim_end_matches(space);
    let body = trimmed.trim_start_matches(space);
    if trimmed.contains('\n') && !command(body) {
        trimmed
    } else {
        body
    }
}

/// The words every one of the threads gets.
#[must_use]
pub fn words(written: &str) -> String {
    let written = trim_message(written);
    let written = if written.is_empty() {
        ATTACHMENTS_ONLY
    } else {
        written
    };
    trim_message(written).to_owned()
}

/// The model as it is sent, or why this one takes no message. `config` is the answer of
/// `server.getConfig`.
///
/// # Errors
///
/// The words the thread then says.
pub fn target(config: &Value, chosen: &ModelSelection) -> Result<ModelSelection, String> {
    let unavailable = || format!("Provider for {} is unavailable.", chosen.model);
    let provider = provider(config, &chosen.instance_id).ok_or_else(unavailable)?;
    let status = provider["status"].as_str().unwrap_or("ready");
    if provider["enabled"] != json!(true)
        || provider["availability"] == "unavailable"
        || status != "ready"
    {
        return Err(unavailable());
    }
    if let Some(why) = blocked(provider, &chosen.model) {
        return Err(why.to_owned());
    }
    Ok(ModelSelection {
        options: options(provider, &chosen.model, &chosen.options),
        ..chosen.clone()
    })
}

fn has_alias(model: &Value, slug: &str) -> bool {
    list(model, "aliases").iter().any(|one| one == slug)
}

/// Why Antigravity cannot take a message.
fn blocked(provider: &Value, model: &str) -> Option<&'static str> {
    if provider["driver"] != "antigravity" {
        return None;
    }
    let slug = model.trim();
    let models = list(provider, "models");
    let auth = provider["auth"]["status"].as_str();
    if provider["installed"] == json!(false) {
        Some("Install Antigravity in provider settings before sending.")
    } else if auth == Some("unauthenticated") {
        Some("Sign in to Antigravity in provider settings before sending.")
    } else if slug.is_empty() {
        Some("Choose an Antigravity model before sending.")
    } else if auth == Some("unknown") {
        None
    } else if models.is_empty() {
        Some("Refresh Antigravity models in provider settings before sending.")
    } else {
        let listed = models
            .iter()
            .any(|one| one["slug"] == slug || has_alias(one, slug));
        (provider["status"] == "ready" && slug != ANTIGRAVITY_DEFAULT && !listed)
            .then_some("That Antigravity model is no longer available. Choose another model.")
    }
}

/// The model the provider lists under this slug, name or alias (`resolveSelectableModel`).
fn found<'a>(provider: &'a Value, slug: &str) -> Option<&'a Value> {
    let slug = slug.trim();
    if slug.is_empty() {
        return None;
    }
    let lower = slug.to_lowercase();
    let models = list(provider, "models");
    let text = |value: &Value| value.as_str().map(str::to_lowercase);
    let by_slug = models.iter().find(|one| one["slug"] == slug);
    by_slug
        .or_else(|| {
            models
                .iter()
                .find(|one| text(&one["name"]).as_ref() == Some(&lower))
        })
        .or_else(|| {
            models.iter().find(|one| {
                let mut aliases = list(one, "aliases").iter();
                aliases.any(|alias| text(alias).as_ref() == Some(&lower))
            })
        })
}

/// One option a model has, without the plan agent, which only the thread's own mode chooses.
struct Descriptor<'a> {
    id: &'a str,
    /// The choices of a list; none of a switch.
    choices: Option<Vec<&'a Value>>,
    current: Option<&'a Value>,
    injected: &'a [Value],
}

fn default_of<'a>(choices: &[&'a Value]) -> Option<&'a Value> {
    let found = choices.iter().find(|one| one["isDefault"] == json!(true))?;
    Some(&found["id"])
}

fn filled(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
}

fn descriptors(model: Option<&Value>) -> Vec<Descriptor<'_>> {
    let Some(model) = model else {
        return Vec::new();
    };
    let all = list(&model["capabilities"], "optionDescriptors").iter();
    all.filter_map(|one| {
        let id = one["id"].as_str()?;
        let mut current = one.get("currentValue");
        let choices = (one["type"] == "select").then(|| {
            let choices = list(one, "options").iter();
            let plan = |choice: &&Value| id == "agent" && choice["id"] == "plan";
            choices.filter(|choice| !plan(choice)).collect::<Vec<_>>()
        });
        if id == "agent"
            && let Some(choices) = &choices
        {
            if choices.is_empty() {
                return None;
            }
            let kept = filled(current).filter(|value| choices.iter().any(|c| c["id"] == **value));
            current = kept.or_else(|| default_of(choices));
        }
        Some(Descriptor {
            id,
            choices,
            current,
            injected: list(one, "promptInjectedValues"),
        })
    })
    .collect()
}

impl Descriptor<'_> {
    /// The value it has once `set` is taken into account.
    fn value(&self, set: Option<&Value>) -> Option<Value> {
        let raw = set.or(self.current);
        let Some(choices) = &self.choices else {
            let on = raw.filter(|value| value.is_boolean());
            return on
                .or(self.current.filter(|value| value.is_boolean()))
                .cloned();
        };
        let usual = filled(self.current).or_else(|| default_of(choices));
        let text = raw.and_then(Value::as_str);
        let text = text.or_else(|| self.current.and_then(Value::as_str));
        let text = text.map(str::trim).filter(|text| !text.is_empty());
        let value = match text {
            None => usual.cloned(),
            Some(text) if choices.is_empty() => Some(text.into()),
            Some(text) => {
                let listed = choices.iter().any(|one| one["id"] == text);
                if listed && self.injected.iter().any(|one| one == text) {
                    default_of(choices).cloned()
                } else if listed {
                    Some(text.into())
                } else {
                    usual.cloned()
                }
            }
        };
        filled(value.as_ref())
            .or_else(|| default_of(choices))
            .cloned()
    }
}

/// The options a message takes along of a chosen model that is listed: those that were set, as the
/// model takes them now.
#[must_use]
pub fn dispatched(config: &Value, chosen: &ModelSelection) -> Option<Vec<OptionValue>> {
    let provider = provider(config, &chosen.instance_id)?;
    found(provider, &chosen.model)?;
    Some(options(provider, &chosen.model, &chosen.options))
}

/// Every option of a chosen model that is listed, as it stands with those that were set: what is
/// kept once one of them was picked (`buildProviderOptionSelectionsFromDescriptors`).
#[must_use]
pub fn complete(config: &Value, chosen: &ModelSelection) -> Option<Vec<OptionValue>> {
    let provider = provider(config, &chosen.instance_id)?;
    found(provider, &chosen.model)?;
    let set = options(provider, &chosen.model, &chosen.options);
    let descriptors = descriptors(found(provider, &chosen.model)).into_iter();
    let each = descriptors.filter_map(|one| {
        let said = set.iter().find(|option| option.id == one.id).cloned();
        said.or_else(|| {
            Some(OptionValue {
                id: one.id.to_owned(),
                value: one.value(None)?,
            })
        })
    });
    Some(each.collect())
}

/// The options that go with a model: those that were set, as the model takes them now
/// (`modelOptionsForDispatch`).
fn options(provider: &Value, slug: &str, set: &[OptionValue]) -> Vec<OptionValue> {
    let driver = provider["driver"].as_str().unwrap_or_default();
    let model = found(provider, slug);
    // These names follow the session's own model rather than name one that is missing.
    let alias = driver == "acpRegistry" && slug == "default";
    if model.is_none() && driver != "antigravity" && !alias && FOUND_WHILE_RUNNING.contains(&driver)
    {
        let plan = |one: &OptionValue| one.id == "agent" && one.value == "plan";
        return set.iter().filter(|one| !plan(one)).cloned().collect();
    }
    let descriptors = descriptors(model);
    let mut set = set.to_vec();
    let switch = |one: &Descriptor<'_>| one.id == "fastMode" && one.choices.is_none();
    if !set.iter().any(|one| one.id == "fastMode") && descriptors.iter().any(switch) {
        set.push(OptionValue {
            id: "fastMode".to_owned(),
            value: false.into(),
        });
    }
    // Ultracode was a level of the effort before it became a switch of its own; it ran at xhigh.
    let ultracode = |one: &OptionValue| one.id == "effort" && one.value == "ultracode";
    let switch = |one: &Descriptor<'_>| one.id == "ultracode" && one.choices.is_none();
    if set
        .iter()
        .find(|one| one.id == "effort")
        .is_some_and(ultracode)
        && descriptors.iter().any(switch)
    {
        for one in &mut set {
            if ultracode(one) {
                one.value = "xhigh".into();
            }
        }
        if !set.iter().any(|one| one.id == "ultracode") {
            set.push(OptionValue {
                id: "ultracode".to_owned(),
                value: true.into(),
            });
        }
    }
    let each = descriptors.iter().filter_map(|descriptor| {
        let chosen = set.iter().find(|one| one.id == descriptor.id)?;
        Some(OptionValue {
            id: descriptor.id.to_owned(),
            value: descriptor.value(Some(&chosen.value))?,
        })
    });
    each.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn chosen(value: &Value) -> ModelSelection {
        let options = list(value, "options").iter().map(|one| OptionValue {
            id: one["id"].as_str().unwrap().to_owned(),
            value: one["value"].clone(),
        });
        ModelSelection {
            instance_id: value["instanceId"].as_str().unwrap().to_owned(),
            model: value["model"].as_str().unwrap().to_owned(),
            options: options.collect(),
        }
    }

    /// `tests/upstream/many.mjs` recorded what the web app's own code makes of the same.
    #[test]
    fn as_the_web_app_sends() {
        let recorded = include_str!("../tests/upstream/expected/many.json");
        let recorded: Value = serde_json::from_str(recorded).unwrap();
        let config = &recorded["config"];
        for case in list(&recorded, "targets") {
            let (asked, web) = (&case[0], &case[1]);
            match target(config, &chosen(asked)) {
                Ok(sent) => assert_eq!(catalog::selection(&sent), web["selection"], "{asked}"),
                Err(why) => assert_eq!(Some(why.as_str()), web["error"].as_str(), "{asked}"),
            }
        }
        for case in list(&recorded, "words") {
            let written = case[0].as_str().unwrap();
            assert_eq!(words(written), case[1].as_str().unwrap(), "{written:?}");
        }
        for case in list(&recorded, "access") {
            let several: Vec<ModelSelection> = list(case, "instances")
                .iter()
                .map(|one| chosen(&json!({"instanceId": one, "model": "m"})))
                .collect();
            let wanted = case["wanted"].as_str().unwrap();
            let wanted = MODES.iter().find(|(mode, _)| *mode == wanted).unwrap().0;
            let (modes, mode) = access(config, &several, wanted);
            assert_eq!(json!(modes), case["modes"], "{case}");
            assert_eq!(json!(mode), case["mode"], "{case}");
        }
    }

    #[test]
    fn a_second_press_takes_a_model_away() {
        let one = chosen(&json!({"instanceId": "a", "model": "x",
            "options": [{"id": "effort", "value": "high"}]}));
        let Toggled::Several(both) = toggle(None, &one, "b", "y") else {
            panic!("one model only");
        };
        assert_eq!(both.len(), 2);
        assert_eq!(
            toggle(Some(&both), &one, "b", "y"),
            Toggled::One(one.clone())
        );
        // The last one that is left goes too: the model of before stays.
        let other = chosen(&json!({"instanceId": "b", "model": "y"}));
        assert_eq!(toggle(None, &one, "a", "x"), Toggled::One(one.clone()));
        assert_eq!(
            toggle(Some(&both), &one, "a", "x"),
            Toggled::One(other.clone())
        );
        assert_eq!(submitted(&both, Some(&one)), [one, other]);
        assert_eq!(label(&[]), "Choose models");
        assert_eq!(label(&["A", "B"]), "A, B");
        assert_eq!(label(&["A", "B", "C", "D"]), "A, B, 2 more");
    }
}
