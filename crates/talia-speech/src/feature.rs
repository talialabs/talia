//! What this crate adds to the server.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use axum::http::Method;
use talia_app::{Environment, EnvironmentCapabilities, Feature, Phase, Registry, ServerOptions};
use talia_auth::SessionCheck;
use talia_kernel::{Env, SecretReader, SettingsReader, SettingsWriter, TranscriptCleanup};

use talia_prims::SystemRandom;

use crate::catalog::Catalog;
use crate::cloud::catalog::Catalogs;
use crate::cloud::net::Net;
use crate::cloud::sign_in::SignIns;
use crate::engine::install::{self, Archive, Installer};
use crate::engine::node::Node;
use crate::fetch::{Digest, Fetcher, Remote};
use crate::http::{self, Speech};
use crate::local::LocalModels;
use crate::m4a;
use crate::platform;
use crate::slot::Slot;
use crate::socket;
use crate::store::Corrupt;
use crate::streams::Streams;

/// Dictation and reading aloud.
#[derive(Default)]
pub struct SpeechFeature {
    providers: Option<String>,
    engine: bool,
    engine_root: Option<PathBuf>,
    packages: Option<String>,
    node: Option<OsString>,
    catalog: Option<String>,
    home: Option<PathBuf>,
    local: Option<String>,
    tidier: Option<String>,
    decoder: Option<PathBuf>,
}

impl SpeechFeature {
    /// For tests: what would go to a provider, or be downloaded, goes to
    /// `origin` instead, as `<origin>/<host><path>`. Nothing else sets it: it
    /// would receive keys.
    #[must_use]
    pub fn with_providers_at(origin: String) -> Self {
        Self {
            providers: Some(origin),
            ..Self::default()
        }
    }

    /// For tests: answers as where an engine is installed already, without
    /// Node.js or a download of it.
    #[must_use]
    pub fn with_engine(mut self) -> Self {
        self.engine = true;
        self
    }

    /// For tests: the dictation engine is made of these archives, a list of
    /// `{into, url, size, sha256}`.
    #[must_use]
    pub fn with_engine_packages(mut self, packages: String) -> Self {
        self.packages = Some(packages);
        self
    }

    /// For tests: the folder below `speech/engine` the reading library of this
    /// machine is installed into.
    #[must_use]
    pub fn reading_engine_folder() -> Option<String> {
        let library = install::library(platform::os(), platform::arch())?;
        Some(http::reading_folder(&library.archives))
    }

    /// For tests: an engine installed in `root`, whose packages may be made
    /// up.
    #[must_use]
    pub fn with_engine_at(mut self, root: PathBuf) -> Self {
        self.engine_root = Some(root);
        self.with_engine()
    }

    /// For tests: the program to run a model with.
    #[must_use]
    pub fn with_node(mut self, program: impl Into<OsString>) -> Self {
        self.node = Some(program.into());
        self
    }

    /// For tests: these dictation models, written as `catalog.json` is, and
    /// `home` as where other programs keep models.
    #[must_use]
    pub fn with_models(mut self, catalog: String, home: PathBuf) -> Self {
        self.catalog = Some(catalog);
        self.home = Some(home);
        self
    }

    /// For tests: the model that tidies English dictation and what runs it,
    /// `{model: {url, size, sha256}, packages: [{into, url, size, sha256}]}`.
    #[must_use]
    pub fn with_tidier(mut self, tidier: String) -> Self {
        self.tidier = Some(tidier);
        self
    }

    /// For tests: the program that decodes M4A, in place of the `ffmpeg` on
    /// `PATH`.
    #[must_use]
    pub fn with_decoder(mut self, program: PathBuf) -> Self {
        self.decoder = Some(program);
        self
    }

    /// For tests: the folder below `speech/engine` the formula packages are
    /// installed into.
    #[must_use]
    pub fn math_engine_folder() -> String {
        install::named("math", &install::math())
    }

    /// For tests: these local reading models, written as `local_files.json` is.
    #[must_use]
    pub fn with_local_models(mut self, files: String) -> Self {
        self.local = Some(files);
        self
    }
}

impl Feature for SpeechFeature {
    fn name(&self) -> &'static str {
        "speech"
    }

    fn register(&self, app: &mut Registry) {
        let env = app.needs::<Env>();
        let catalog = self.catalog.as_deref().map(Catalog::of);
        let node = self.node.clone().map(Node::at);
        let speech = Arc::new(Speech {
            auth: app.needs::<dyn SessionCheck>(),
            env: env.clone(),
            options: app.needs::<ServerOptions>(),
            settings: app.needs::<dyn SettingsReader>(),
            writer: app.wants::<dyn SettingsWriter>(),
            secrets: app.wants::<dyn SecretReader>(),
            net: Net::new(self.providers.clone(), env.clone()),
            fetcher: Arc::new(Fetcher::new(self.providers.clone(), env)),
            catalog: catalog.unwrap_or_default(),
            node: node.unwrap_or_else(Node::from_environment),
            home: self
                .home
                .clone()
                .unwrap_or_else(|| std::env::home_dir().unwrap_or_default()),
            dictation: Arc::new(Slot::default()),
            synthesis: Arc::new(Slot::default()),
            local: self
                .local
                .as_deref()
                .map(LocalModels::of)
                .unwrap_or_default(),
            installer: Arc::new(Installer::default()),
            corrupt: Corrupt::default(),
            catalogs: Catalogs::default(),
            engine: self.engine,
            engine_root: self.engine_root.clone(),
            packages: self.packages.as_deref().map(install::made_up),
            recognizer: Arc::default(),
            formulas: Arc::default(),
            decoder: m4a::Decoder::new(self.decoder.clone().or_else(m4a::find)),
            tidier: self.tidier.as_deref().and_then(tidier),
            readers: Arc::default(),
            silence_retry: AtomicI64::new(i64::MIN),
            cleanup: app.wants::<dyn TranscriptCleanup>(),
            streams: Streams::default(),
            sign_ins: SignIns::default(),
            random: Arc::new(SystemRandom),
            environment: app.wants::<dyn Environment>(),
        });
        let capabilities = &mut app.slot::<EnvironmentCapabilities>().0;
        let flags = [
            ("voiceTranscription", speech.may_dictate().into()),
            ("cloudVoiceTranscription", true.into()),
            ("voicePcm16", true.into()),
            // Without a decoder M4A only goes on to providers, as it is.
            (
                "voiceM4a",
                if speech.decoder.present() {
                    "decode"
                } else {
                    "passthrough"
                }
                .into(),
            ),
        ];
        capabilities.extend(flags.map(|(name, value)| (name.to_owned(), value)));
        let opened = Arc::clone(&speech);
        app.on_start(Phase::Background, move |_| {
            let store = opened.store();
            async move {
                let cleaned = tokio::task::spawn_blocking(move || store.clean_up());
                cleaned.await.map_err(Into::into)
            }
        });
        let closing = [&speech.dictation, &speech.synthesis].map(Arc::clone);
        let recognizer = Arc::clone(&speech.recognizer);
        let readers = Arc::clone(&speech.readers);
        let formulas = Arc::clone(&speech.formulas);
        app.on_stop(move || {
            closing.iter().for_each(|slot| slot.close());
            let (recognizer, readers) = (Arc::clone(&recognizer), Arc::clone(&readers));
            let formulas = Arc::clone(&formulas);
            async move {
                formulas.close().await;
                readers.close().await;
                recognizer.close().await;
                Ok(())
            }
        });
        http::register(app, &speech);
        app.http(Method::GET, "/ws/voice", socket::route(&speech));
    }
}

/// A test's tidying model and what runs it.
fn tidier(json: &str) -> Option<(Remote, Vec<Archive>)> {
    #[derive(serde::Deserialize)]
    struct Model {
        url: String,
        size: u64,
        sha256: String,
    }
    #[derive(serde::Deserialize)]
    struct Listed {
        model: Model,
        packages: serde_json::Value,
    }
    let listed: Listed = serde_json::from_str(json).ok()?;
    let model = Remote {
        url: listed.model.url,
        size: listed.model.size,
        digest: Digest::Sha256(listed.model.sha256),
    };
    Some((model, install::made_up(&listed.packages.to_string())))
}
