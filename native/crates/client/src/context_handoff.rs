//! The line where the work went on from a summary, with another agent or another model
//! (`resolveHandoffEndpoints` of `packages/client-runtime`).

use std::sync::Arc;

use crate::thread::{Item, Kind};
use crate::wire::{Run, TurnItem};

/// Where a context handoff came from and where it went.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Each agent the work came from; none where nothing ran before.
    pub from: Vec<End>,
    pub to: End,
}

/// An agent, and the model it worked with where that is known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct End {
    pub instance: String,
    pub model: Option<String>,
}

pub(crate) fn of(item: &mut TurnItem) -> Line {
    let selections = item.from_model_selections.take().unwrap_or_default();
    let from = if selections.is_empty() {
        let instances = std::mem::take(&mut item.from_provider_instance_ids);
        let end = |instance| End {
            instance,
            model: None,
        };
        instances.into_iter().map(end).collect()
    } else {
        let end = |selection: crate::wire::ModelSelection| End {
            instance: selection.instance_id,
            model: Some(selection.model),
        };
        selections.into_iter().map(end).collect()
    };
    let to = End {
        instance: item.to_provider_instance_id.take().unwrap_or_default(),
        model: item.to_model.take(),
    };
    Line { from, to }
}

/// `item` with the models its runs tell, where the server did not write them in it.
pub(crate) fn filled(item: &Arc<Item>, line: &Line, runs: &[Run]) -> Arc<Item> {
    if line
        .from
        .iter()
        .chain([&line.to])
        .all(|end| end.model.is_some())
    {
        return Arc::clone(item);
    }
    let own = runs.iter().rfind(|run| Some(&run.id) == item.run.as_ref());
    let on = |run: &Run, instance: &str| run.provider_instance_id.as_deref() == Some(instance);
    let model = |run: &Run| Some(run.model_selection.as_ref()?.model.clone());
    let mut line = line.clone();
    for end in line.from.iter_mut().filter(|end| end.model.is_none()) {
        // What that agent ran last before this turn.
        end.model = (runs.iter())
            .filter(|run| on(run, &end.instance))
            .filter(|run| own.is_none_or(|own| run.ordinal < own.ordinal))
            .max_by_key(|run| run.ordinal)
            .and_then(model);
    }
    if line.to.model.is_none() {
        let own = own.filter(|run| on(run, &line.to.instance));
        line.to.model = own.and_then(model);
    }
    let mut item = Item::clone(item);
    item.kind = Kind::ContextHandoff(Box::new(line));
    Arc::new(item)
}
