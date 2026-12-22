//! The models a session goes by: the adapter's `modelCatalog`, read again at
//! each turn and steer so that a downloaded manifest applies, and
//! `routeModelCatalog`, which gives them the ids its CLI takes.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value};
use talia_claude_events::Models;
use talia_model::ModelSelection;

use super::Shared;
use crate::catalog::Catalog;

#[derive(Clone)]
struct Latest {
    /// As the manifest and the user's own models have them.
    loaded: Arc<Catalog>,
    /// The same with the ids the CLI of the latest turn takes.
    routed: Arc<Catalog>,
}

pub(super) struct Offered(Mutex<Latest>);

impl Offered {
    pub fn new(loaded: Arc<Catalog>) -> Self {
        let routed = Arc::clone(&loaded);
        Self(Mutex::new(Latest { loaded, routed }))
    }

    fn latest(&self) -> Latest {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, latest: Latest) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = latest;
    }

    pub fn reload(&self, loaded: Arc<Catalog>) {
        let routed = Arc::clone(&loaded);
        self.set(Latest { loaded, routed });
    }

    /// The models as read last, without any CLI's ids.
    pub fn loaded(&self) -> Arc<Catalog> {
        self.latest().loaded
    }
}

/// What the event translation asks. A CLI names the windows it has by the ids
/// it was sent, so those count.
impl Models for Offered {
    fn slug(&self, model: &str) -> String {
        self.latest().routed.slug(model)
    }

    fn reported_slug(&self, model: &str) -> String {
        self.latest().routed.reported_slug(model)
    }

    fn context_window(&self, selection: &ModelSelection) -> Option<u64> {
        self.latest().routed.context_window(selection)
    }

    fn api_model_id(&self, selection: &ModelSelection) -> String {
        self.latest().routed.api_model_id(selection)
    }

    fn offers_effort(&self, model: &str, effort: &str) -> bool {
        self.latest().routed.offers_effort(model, effort)
    }

    fn name(&self, model: &str) -> String {
        self.latest().routed.name(model)
    }
}

impl Shared {
    /// The models for a CLI that runs in `cwd` with these launch settings.
    pub(super) fn models_for(
        &self,
        cwd: Option<&str>,
        launch: Option<&Map<String, Value>>,
    ) -> Arc<Catalog> {
        let loaded = self.offered.loaded();
        let routes = self.adapter.host.models.routes(self.adapter.id.as_str());
        let key = || self.adapter.instance.model_settings_key(cwd);
        let routed = match routes.apply(&loaded, launch, key) {
            Some(routed) => Arc::new(routed),
            None => Arc::clone(&loaded),
        };
        self.offered.set(Latest {
            loaded,
            routed: Arc::clone(&routed),
        });
        routed
    }
}
