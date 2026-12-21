//! The settings' share of `subscribeServerConfig` (`ws.ts:2341-2345`,
//! `2759-2768`): the `settings` of the snapshot, then a `settingsUpdated` event
//! after each change.

use std::sync::Arc;

use futures_util::stream::{self, BoxStream};
use serde_json::{Map, Value, json};
use talia_app::{ClientSession, ConfigPart};
use tokio::sync::broadcast::{self, error::RecvError};

use crate::client::SettingsClient;
use crate::service::{SettingsService, client_form, unreadable_client_form};

/// The `ServerConfig.settings` part of a server's config.
pub(crate) fn settings_of(
    service: &SettingsService,
    session: &ClientSession,
) -> Map<String, Value> {
    let client = SettingsClient::from_query(&session.query);
    let settings = service.client_settings(client).or_else(|error| {
        tracing::error!(%error, "failed to read the settings for a client");
        unreadable_client_form(client)
    });
    match settings {
        Ok(settings) => Map::from_iter([("settings".to_owned(), settings)]),
        // Only a broken schema export gets here; the client reports the gap.
        Err(error) => {
            tracing::error!(%error, "failed to encode the settings");
            Map::new()
        }
    }
}

fn event(settings: &Value, client: SettingsClient) -> Option<Value> {
    match client_form(settings, client) {
        Ok(settings) => Some(json!({
            "version": 1,
            "type": "settingsUpdated",
            "payload": { "settings": settings },
        })),
        Err(error) => {
            tracing::error!(%error, "failed to encode changed settings");
            None
        }
    }
}

/// One `settingsUpdated` per change from now on.
pub(crate) fn updates(
    changes: broadcast::Receiver<Arc<Value>>,
    session: &ClientSession,
) -> BoxStream<'static, Value> {
    let client = SettingsClient::from_query(&session.query);
    Box::pin(stream::unfold(changes, move |mut changes| async move {
        loop {
            match changes.recv().await {
                Ok(settings) => {
                    if let Some(event) = event(&settings, client) {
                        return Some((event, changes));
                    }
                }
                // Each change holds all the settings: the next one says it all.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    }))
}

/// Filled into `ConfigParts`.
pub(crate) struct SettingsPart<S>(pub S);

impl<S> ConfigPart for SettingsPart<S>
where
    S: Fn() -> Arc<SettingsService> + Send + Sync,
{
    fn current(&self, session: &ClientSession, _input: &Value) -> Map<String, Value> {
        settings_of(&(self.0)(), session)
    }

    fn events(&self, session: &ClientSession, _input: &Value) -> BoxStream<'static, Value> {
        updates((self.0)().changes(), session)
    }
}
