//! What the agent changes of the selection the user made, which the thread takes
//! over when a turn ends (`reportAgentSelectionChanges`).

use std::collections::HashMap;

use talia_contracts::{ProviderOptionSelectionValue, TrimmedNonEmptyString};
use talia_model::*;
use talia_provider::{AdapterEvent, SelectionChange};

use super::State;
use super::open::SESSION_MODE_OPTION;
use crate::runtime::{Runtime, choice_id, model_option, offers};

/// What every mode of the session stands at, by the ids the app has (`readModes`).
pub(super) fn read_modes(runtime: &Runtime) -> HashMap<String, String> {
    let mut modes = HashMap::new();
    for option in runtime.config_options() {
        let mode = matches!(
            option["category"].as_str(),
            Some("mode" | "collaboration_mode")
        );
        if option["type"] != "select" || !mode {
            continue;
        }
        let value = option["currentValue"].as_str().and_then(choice_id);
        if let (Some(id), Some(value)) = (option["id"].as_str(), value) {
            modes.insert(id.to_owned(), value);
        }
    }
    if !modes.contains_key(SESSION_MODE_OPTION)
        && let Some(mode) = runtime.mode().as_deref().and_then(choice_id)
    {
        modes.insert(SESSION_MODE_OPTION.to_owned(), mode);
    }
    modes
}

impl State {
    /// The change to tell the thread of, if the agent made one. Setting the old
    /// mode again would undo what the agent did on purpose, such as leaving plan
    /// mode once the plan was approved, so the thread takes the new one, and
    /// picking the old one again is a real change. The same for a model the
    /// agent kept although another was picked.
    pub(super) fn selection_changes(&mut self, thread: &ThreadId) -> Option<AdapterEvent> {
        let runtime = self.runtime.as_ref()?;
        let selection = &mut self.configured.as_mut()?.selection;
        let options = runtime.config_options();
        let model = model_option(&options).and_then(|option| {
            let current = option["currentValue"].as_str()?;
            let kept = current != selection.model.as_str() && offers(option, &selection.model);
            let current = TrimmedNonEmptyString::new(current).ok()?;
            kept.then(|| {
                let from = std::mem::replace(&mut selection.model, current);
                (
                    from.as_str().to_owned(),
                    selection.model.as_str().to_owned(),
                )
            })
        });
        let live = read_modes(runtime);
        let mut changes = Vec::new();
        for option in selection.options.iter_mut().flat_map(|all| all.iter_mut()) {
            let id = option.id.as_str();
            let ProviderOptionSelectionValue::TrimmedNonEmptyString(chosen) = &option.value else {
                continue;
            };
            let Some(value) = live.get(id) else { continue };
            if self.configured_modes.get(id) == Some(value) || value == chosen.as_str() {
                continue;
            }
            let Ok(to) = TrimmedNonEmptyString::new(value) else {
                continue;
            };
            changes.push(SelectionChange {
                id: id.to_owned(),
                from: chosen.as_str().to_owned(),
                to: value.clone(),
            });
            option.value = ProviderOptionSelectionValue::TrimmedNonEmptyString(to);
        }
        if changes.is_empty() && model.is_none() {
            return None;
        }
        self.configured_modes = live;
        Some(AdapterEvent::ModelSelectionUpdated {
            thread: thread.clone(),
            instance: selection.instance_id.clone(),
            model,
            changes,
        })
    }
}
