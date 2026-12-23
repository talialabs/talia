//! Secrets that settings name in a password manager instead of holding them
//! (upstream `secrets/`, `secret-provider-core`, `secret-provider-onepassword`).
//!
//! Upstream has one kind of provider, 1Password, read with the user's `op`
//! command line. A secret read here is held in memory and handed to whoever
//! asked for it through [`talia_kernel::SecretReader`]; it goes into no
//! argument, log line, error, file or database.
//!
//! The files that see a secret are `one_password.rs`, which reads it, and
//! `resolver.rs`, which holds it.

pub mod definition;
mod flags;
mod one_password;
mod resolver;

use std::ffi::OsString;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{ConfigParts, Feature, FixedConfig, Need, Registry};
use talia_contracts::SecretReference;
use talia_kernel::{Env, SecretReader, SettingsReader};
use talia_provider::Secret;

pub use resolver::{Providers, Resolver};

impl Resolver {
    /// Reads `op` with `environment` for the providers `providers` names.
    pub fn over(environment: Vec<(OsString, OsString)>, env: Env, providers: Providers) -> Self {
        Self::new(providers, one_password::OnePassword::new(environment, env))
    }
}

/// Registers [`SecretReader`], and tells the web app what it may offer.
pub struct SecretsFeature {
    environment: Vec<(OsString, OsString)>,
}

impl SecretsFeature {
    /// `environment` is what a password manager's command line is run with,
    /// where it is looked for, and where the feature flags are read.
    pub fn new(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            environment: environment.into_iter().collect(),
        }
    }

    /// The `secrets` fields of the server config.
    fn config(&self) -> FixedConfig {
        let flags = self
            .environment
            .iter()
            .find(|(name, _)| name == "T3CODE_FEATURE_FLAGS")
            .and_then(|(_, value)| value.to_str());
        let mut config = FixedConfig::flags(&[
            "secretProviderSettings",
            "secretReferences",
            "secretRequestReferences",
            "pastedSecretReferences",
        ]);
        let shown = flags::secret_providers(flags);
        let flags = serde_json::json!({ "secretProviders": shown });
        config.0.insert("featureFlags".to_owned(), flags);
        config
    }
}

impl Default for SecretsFeature {
    fn default() -> Self {
        Self::new(std::env::vars_os())
    }
}

impl Feature for SecretsFeature {
    fn name(&self) -> &'static str {
        "secrets"
    }

    fn register(&self, app: &mut Registry) {
        let reader = Lazy {
            environment: self.environment.clone(),
            env: app.needs::<Env>(),
            settings: app.needs::<dyn SettingsReader>(),
            resolver: OnceLock::new(),
        };
        app.provides::<dyn SecretReader>(Arc::new(reader));
        let config = Arc::new(self.config());
        app.slot::<ConfigParts>().0.push(config);
    }
}

/// The resolver, built once the services it asks for are there.
struct Lazy {
    environment: Vec<(OsString, OsString)>,
    env: Need<Env>,
    settings: Need<dyn SettingsReader>,
    resolver: OnceLock<Resolver>,
}

impl Lazy {
    fn get(&self) -> &Resolver {
        self.resolver.get_or_init(|| {
            let settings = Arc::clone(self.settings.get());
            let providers: Providers = Box::new(move || {
                let settings = settings.current();
                serde_json::to_value(&settings.secret_providers).unwrap_or(Value::Null)
            });
            Resolver::over(
                self.environment.clone(),
                Env::clone(self.env.get()),
                providers,
            )
        })
    }
}

#[async_trait]
impl SecretReader for Lazy {
    async fn read(&self, references: &[SecretReference], fresh: bool) -> Vec<Option<Secret>> {
        self.get().read(references, fresh).await
    }

    async fn invalidate(&self, references: Option<&[SecretReference]>) {
        self.get().invalidate(references).await;
    }

    fn holds(&self, references: &[SecretReference]) -> bool {
        self.get().holds(references)
    }

    fn label(&self, provider: &str) -> String {
        self.get().label(provider)
    }
}
