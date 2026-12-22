//! What this crate adds to the server.

use std::sync::Arc;

use axum::http::Method;
use talia_app::{EnvironmentCapabilities, Feature, Registry, ServerOptions};
use talia_auth::SessionCheck;
use talia_kernel::{Env, SettingsReader, SettingsWriter};

use crate::cloud::catalog::Catalogs;
use crate::cloud::net::Net;
use crate::http::{self, Speech};
use crate::platform;
use crate::socket;
use crate::streams::Streams;

/// Dictation and reading aloud.
#[derive(Default)]
pub struct SpeechFeature {
    providers: Option<String>,
}

impl SpeechFeature {
    /// For tests: what would go to a provider goes to `origin` instead, as
    /// `<origin>/<host><path>`. Nothing else sets it: it would receive keys.
    #[must_use]
    pub fn with_providers_at(origin: String) -> Self {
        Self {
            providers: Some(origin),
        }
    }
}

impl Feature for SpeechFeature {
    fn name(&self) -> &'static str {
        "speech"
    }

    fn register(&self, app: &mut Registry) {
        let speech = Arc::new(Speech {
            auth: app.needs::<dyn SessionCheck>(),
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            settings: app.needs::<dyn SettingsReader>(),
            writer: app.wants::<dyn SettingsWriter>(),
            net: Net::faked(self.providers.clone()),
            catalogs: Catalogs::default(),
            streams: Streams::default(),
        });
        let capabilities = &mut app.slot::<EnvironmentCapabilities>().0;
        let flags = [
            ("voiceTranscription", platform::dictation_supported().into()),
            ("cloudVoiceTranscription", true.into()),
            ("voicePcm16", true.into()),
            // M4A goes to providers as it is; there is no decoder here.
            ("voiceM4a", "passthrough".into()),
        ];
        capabilities.extend(flags.map(|(name, value)| (name.to_owned(), value)));
        http::register(app, &speech);
        app.http(Method::GET, "/ws/voice", socket::route(&speech));
    }
}
