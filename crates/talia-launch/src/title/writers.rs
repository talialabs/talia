//! Everybody who can write a short text: Claude, and the drivers whose crates
//! bring a generator of their own.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Registry, ServerOptions, Want};
use talia_kernel::{
    DriverList, Env, ProviderSnapshots, SecretReader, SettingsReader, TextGenerator, TextQuestion,
    instance_references, resolve_instance, unreadable_instance,
};

use super::writer::stand_in;
use super::{ClaudeTitles, TitleError, claude};

pub(crate) struct Writers {
    claude: ClaudeTitles,
    others: Vec<Arc<dyn TextGenerator>>,
    health: Health,
}

/// What tells whether an instance can write now, and reads what one names.
#[derive(Clone)]
pub(crate) struct Health {
    pub settings: Want<dyn SettingsReader>,
    pub providers: Want<dyn ProviderSnapshots>,
    pub secrets: Want<dyn SecretReader>,
}

impl Health {
    pub fn of(app: &mut Registry) -> Self {
        Self {
            settings: app.wants(),
            providers: app.wants(),
            secrets: app.wants(),
        }
    }
}

impl Writers {
    pub fn of_this_server(
        options: &ServerOptions,
        env: &Env,
        drivers: &DriverList,
        health: &Health,
    ) -> Self {
        let others = drivers.0.iter();
        Self {
            claude: claude::of_this_server(options, env),
            others: others
                .filter_map(|driver| driver.text_generator())
                .collect(),
            health: health.clone(),
        }
    }

    /// The same question for another instance, when this one cannot answer.
    fn redirected(&self, question: &TextQuestion) -> Option<TextQuestion> {
        let settings = self.health.settings.get()?.current();
        let providers = self.health.providers.get()?.current();
        let writes = |driver: &str| self.writes(driver);
        let writer = stand_in(&settings, &providers, &question.selection, &writes)?;
        Some(TextQuestion {
            instance: writer.instance,
            selection: writer.selection,
            ..question.clone()
        })
    }

    /// The question with the secrets its instance names put in, for the driver
    /// that runs it.
    async fn hydrated(&self, question: &TextQuestion) -> Result<Option<TextQuestion>, String> {
        if instance_references(&question.instance).is_empty() {
            return Ok(None);
        }
        let mut asked = question.clone();
        let reader = self.health.secrets.get().map(Arc::as_ref);
        let unreadable = resolve_instance(reader, &mut asked.instance).await;
        if unreadable.is_empty() {
            Ok(Some(asked))
        } else {
            Err(unreadable_instance(&unreadable))
        }
    }

    fn of(&self, driver: &str) -> Option<&dyn TextGenerator> {
        let mut others = self.others.iter().map(|other| &**other);
        if self.claude.writes(driver) {
            return Some(&self.claude);
        }
        others.find(|other| other.writes(driver))
    }
}

/// The driver of the instance that is asked.
fn driver(question: &TextQuestion) -> &str {
    let named = question.instance["driver"].as_str();
    named.unwrap_or(question.selection.instance_id.as_str())
}

/// An answer that does not fit the schema.
pub(crate) fn invalid(question: &TextQuestion) -> TitleError {
    let name = match driver(question) {
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        _ => "Claude",
    };
    TitleError(format!("{name} returned invalid structured output."))
}

#[async_trait]
impl TextGenerator for Writers {
    fn writes(&self, driver: &str) -> bool {
        self.of(driver).is_some()
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        let redirected = self.redirected(question);
        let question = redirected.as_ref().unwrap_or(question);
        let hydrated = self.hydrated(question).await?;
        let question = hydrated.as_ref().unwrap_or(question);
        match self.of(driver(question)) {
            Some(generator) => generator.ask(question).await,
            None => Err(super::writer::NO_GENERATOR.to_owned()),
        }
    }
}
