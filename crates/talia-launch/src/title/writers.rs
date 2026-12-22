//! Everybody who can write a short text: Claude, and the drivers whose crates
//! bring a generator of their own.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Registry, ServerOptions, Want};
use talia_kernel::{
    DriverList, Env, ProviderSnapshots, SettingsReader, TextGenerator, TextQuestion,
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

/// What tells whether an instance can write now.
#[derive(Clone)]
pub(crate) struct Health {
    pub settings: Want<dyn SettingsReader>,
    pub providers: Want<dyn ProviderSnapshots>,
}

impl Health {
    pub fn of(app: &mut Registry) -> Self {
        Self {
            settings: app.wants(),
            providers: app.wants(),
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
        let redirected = self.redirected(question).map_err(|error| error.0)?;
        let question = redirected.as_ref().unwrap_or(question);
        match self.of(driver(question)) {
            Some(generator) => generator.ask(question).await,
            None => Err(super::writer::NO_GENERATOR.to_owned()),
        }
    }
}
