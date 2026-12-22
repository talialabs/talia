//! What a running session says its agent offers, laid over the entry that a
//! test session made (`applyAcpRegistryLiveConfiguration` in `driver.ts`).

use serde_json::{Value, json};
use talia_acp::runtime::Runtime;

use crate::configuration::{self, Configuration, Model};
use crate::snapshot::{models, with_audio};

/// The models, options and abilities of an open session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    pub configuration: Configuration,
    pub audio: bool,
}

/// What an open session says now.
#[must_use]
pub fn read(runtime: &Runtime) -> Live {
    let listed = runtime.session_modes();
    let modes = (!listed.is_empty())
        .then(|| json!({"currentModeId": runtime.mode(), "availableModes": listed}));
    let answer = json!({"configOptions": runtime.config_options(), "modes": modes});
    let modes = configuration::modes(&answer);
    let offered = runtime.models();
    Live {
        configuration: configuration::configuration(
            configuration::options(&answer),
            modes.as_ref(),
            offered.as_ref(),
        ),
        audio: runtime.initialized()["agentCapabilities"]["promptCapabilities"]["audio"] == true,
    }
}

/// `withAcpRegistryDefaultModel`
fn with_default(shown: &[Value], current: Option<&str>) -> Vec<Value> {
    let mut shown = shown.to_vec();
    if let Some(current) = current {
        for model in shown.iter_mut().filter_map(Value::as_object_mut) {
            if model.get("isCustom") == Some(&Value::Bool(true)) {
                continue;
            }
            if model.get("slug").and_then(Value::as_str) == Some(current) {
                model.insert("isDefault".to_owned(), Value::Bool(true));
            } else {
                model.shift_remove("isDefault");
            }
        }
    }
    shown
}

/// The models of the entry once the session has spoken. `shown` are the ones
/// the entry had, `earlier` those last shown with a session's say in them.
#[must_use]
pub fn apply(shown: &[Value], live: &Live, custom: &[Value], earlier: &[Value]) -> Vec<Value> {
    let found = &live.configuration;
    let probed: Vec<&Value> = shown.iter().filter(|it| it["isCustom"] != true).collect();
    // A cold session can list one placeholder before its catalog settles.
    let provisional = found.models.len() == 1 && !found.from_select && probed.len() > 1;
    let use_live = !found.models.is_empty() && !provisional;
    let is_probed = |slug: &str| probed.iter().any(|it| it["slug"] == slug);
    let selected = found
        .current
        .as_deref()
        .filter(|current| is_probed(current))
        .or_else(|| {
            let default = probed.iter().find(|it| it["isDefault"] == true);
            default.and_then(|it| it["slug"].as_str())
        });
    let previous = if earlier.is_empty() { shown } else { earlier };
    let previous: Vec<Value> = previous
        .iter()
        .filter(|it| it["isCustom"] != true)
        .cloned()
        .collect();
    let built = if use_live {
        models(Some(found), custom, &previous)
    } else if found.options.is_empty() {
        with_default(shown, selected)
    } else {
        let listed = probed.iter().filter_map(|model| {
            Some(Model {
                id: model["slug"].as_str()?.to_owned(),
                name: model["name"].as_str()?.to_owned(),
                reasoning: None,
            })
        });
        let discovery = Configuration {
            models: listed.collect(),
            current: selected.map(str::to_owned),
            ..found.clone()
        };
        models(Some(&discovery), custom, &previous)
    };
    with_audio(built, live.audio)
}
