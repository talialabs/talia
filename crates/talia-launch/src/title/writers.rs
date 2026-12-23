//! Everybody who can write a short text: Claude, the drivers whose crates
//! bring a generator of their own, and the model APIs set up in settings.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Registry, ServerOptions, Want};
use talia_claude::ClaudeModels;
use talia_kernel::{
    DriverList, Env, ModelApis, ProviderSnapshots, SecretReader, Sessions, SettingsReader,
    TextGenerator, TextQuestion, instance_references, resolve_instance, unreadable_instance,
};
use talia_prims::clock::Clock;

use super::writer::Situation;
use super::{ClaudeTitles, TitleError, claude};

pub(crate) struct Writers {
    claude: ClaudeTitles,
    others: Vec<Arc<dyn TextGenerator>>,
    health: Health,
    clock: Arc<dyn Clock>,
}

/// What the writers ask the server for: whether an instance can write now, the
/// secrets it names, and the models Claude is asked with.
#[derive(Clone)]
pub(crate) struct Health {
    pub settings: Want<dyn SettingsReader>,
    pub providers: Want<dyn ProviderSnapshots>,
    pub secrets: Want<dyn SecretReader>,
    pub apis: Want<dyn ModelApis>,
    pub models: Want<ClaudeModels>,
    pub sessions: Want<dyn Sessions>,
}

impl Health {
    pub fn of(app: &mut Registry) -> Self {
        Self {
            settings: app.wants(),
            providers: app.wants(),
            secrets: app.wants(),
            apis: app.wants(),
            models: app.wants(),
            sessions: app.wants(),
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
        let mut claude = claude::of_this_server(options, env);
        if let Some(models) = health.models.get() {
            claude = claude.with_models(Arc::clone(models));
        }
        Self {
            claude,
            others: others
                .filter_map(|driver| driver.text_generator())
                .collect(),
            health: health.clone(),
            clock: Arc::clone(&env.clock),
        }
    }

    /// The same question for another instance or model, when this one cannot
    /// answer.
    fn redirected(&self, question: &TextQuestion) -> Result<Option<TextQuestion>, TitleError> {
        let (settings, providers) = (self.health.settings.get(), self.health.providers.get());
        let (Some(settings), Some(providers)) = (settings, providers) else {
            return Ok(None);
        };
        let situation = Situation {
            settings: &settings.current(),
            providers: &providers.current(),
            project: question.project.as_deref(),
            now: self.clock.now_millis(),
            writes: &|driver| self.writes(driver),
        };
        let writer = situation.stand_in(&question.selection)?;
        Ok(writer.map(|writer| TextQuestion {
            instance: writer.instance,
            selection: writer.selection,
            ..question.clone()
        }))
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
        "opencode" => "OpenCode",
        _ => "Claude",
    };
    TitleError(format!("{name} returned invalid structured output."))
}

#[async_trait]
impl TextGenerator for Writers {
    fn writes(&self, driver: &str) -> bool {
        self.of(driver).is_some()
    }

    /// The asker has chosen who can: nobody stands in here.
    async fn investigate(&self, question: &TextQuestion, project: &Path) -> Result<Value, String> {
        match self.of(driver(question)) {
            Some(generator) => generator.investigate(question, project).await,
            None => Err(super::writer::NO_GENERATOR.to_owned()),
        }
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        // A model API wins over an instance of the same name.
        if let Some(apis) = self.health.apis.get()
            && let Some(answer) = apis.ask(question).await
        {
            return answer;
        }
        let redirected = self.redirected(question).map_err(|error| error.0)?;
        let question = redirected.as_ref().unwrap_or(question);
        // Not while the instance's program is replaced (`TextGeneration.ts`).
        let _entered = match self.health.sessions.get() {
            Some(sessions) => Some(
                sessions
                    .enter_instance(&question.selection.instance_id)
                    .await,
            ),
            None => None,
        };
        let hydrated = self.hydrated(question).await?;
        let question = hydrated.as_ref().unwrap_or(question);
        match self.of(driver(question)) {
            Some(generator) => generator.ask(question).await,
            None => Err(super::writer::NO_GENERATOR.to_owned()),
        }
    }
}
