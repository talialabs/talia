//! What this crate adds to the server.

use std::sync::Arc;

use axum::http::Method;
use talia_app::{Environment, EnvironmentCapabilities, Feature, Registry, ServerOptions};
use talia_auth::SessionCheck;
use talia_kernel::{Env, SecretReader, SettingsReader, SettingsWriter, TranscriptCleanup};

use talia_prims::SystemRandom;

use crate::cloud::catalog::Catalogs;
use crate::cloud::net::Net;
use crate::cloud::sign_in::SignIns;
use crate::http::{self, Speech};
use crate::socket;
use crate::streams::Streams;

/// Dictation and reading aloud.
#[derive(Default)]
pub struct SpeechFeature {
    providers: Option<String>,
    engine: bool,
}

impl SpeechFeature {
    /// For tests: what would go to a provider goes to `origin` instead, as
    /// `<origin>/<host><path>`. Nothing else sets it: it would receive keys.
    #[must_use]
    pub fn with_providers_at(origin: String) -> Self {
        Self {
            providers: Some(origin),
            engine: false,
        }
    }

    /// For tests: answers as upstream does where a speech engine runs, to be
    /// compared with it. This server has none yet and says so.
    #[must_use]
    pub fn with_engine(mut self) -> Self {
        self.engine = true;
        self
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
            secrets: app.wants::<dyn SecretReader>(),
            net: Net::new(self.providers.clone(), app.needs::<Env>()),
            catalogs: Catalogs::default(),
            engine: self.engine,
            cleanup: app.wants::<dyn TranscriptCleanup>(),
            streams: Streams::default(),
            sign_ins: SignIns::default(),
            random: Arc::new(SystemRandom),
            environment: app.wants::<dyn Environment>(),
        });
        let capabilities = &mut app.slot::<EnvironmentCapabilities>().0;
        let flags = [
            (
                "voiceTranscription",
                speech.unsupported_reason().is_none().into(),
            ),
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
