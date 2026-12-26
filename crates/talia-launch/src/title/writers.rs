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

/// What upstream calls a driver's writer in its errors (the callers of
/// `decodeJsonReply`, and the generators of Claude, Codex and Muse).
fn writer_name(driver: &str) -> &str {
    match driver {
        "claudeAgent" => "Claude",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "opencode" => "OpenCode",
        "cursor" => "Cursor SDK",
        "acpRegistry" => "ACP agent",
        "pi" => "Pi",
        "muse" => "Muse",
        other => other,
    }
}

/// An answer that does not fit the schema.
pub(crate) fn invalid(question: &TextQuestion) -> TitleError {
    let name = writer_name(driver(question));
    TitleError(format!("{name} returned invalid structured output."))
}

/// Whether every field has the schema's kind, and every required text is
/// there, as upstream's decoding of an answer asks.
fn fits(schema: &str, answer: &Value) -> bool {
    let Ok(schema) = serde_json::from_str::<Value>(schema) else {
        return false;
    };
    let (Some(properties), Some(answer)) = (schema["properties"].as_object(), answer.as_object())
    else {
        return false;
    };
    let required = |name: &str| {
        let all = schema["required"].as_array();
        all.is_some_and(|all| all.iter().any(|it| it == name))
    };
    properties.iter().all(|(name, property)| {
        let kind = property["type"].as_str();
        match answer.get(name) {
            Some(value) if kind == Some("string") => value.is_string(),
            Some(value) if kind == Some("boolean") => value.is_boolean(),
            Some(_) => true,
            None => kind != Some("string") || !required(name),
        }
    })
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
        self.answered(question, true).await
    }

    /// Nobody stands in: the person has chosen who reads their words.
    async fn ask_without_tools(&self, question: &TextQuestion) -> Result<Value, String> {
        self.answered(question, false).await
    }
}

impl Writers {
    async fn answered(&self, question: &TextQuestion, as_usual: bool) -> Result<Value, String> {
        // A model API wins over an instance of the same name. It has no tools.
        if let Some(apis) = self.health.apis.get()
            && let Some(answer) = apis.ask(question).await
        {
            return answer;
        }
        let redirected = match as_usual {
            true => self.redirected(question).map_err(|error| error.0)?,
            false => None,
        };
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
        let Some(generator) = self.of(driver(question)) else {
            return Err(super::writer::NO_GENERATOR.to_owned());
        };
        let answer = match as_usual {
            true => generator.ask(question).await?,
            false => generator.ask_without_tools(question).await?,
        };
        // Here it is known who answered, also when another stood in.
        if !fits(question.schema, &answer) {
            return Err(invalid(question).0);
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use talia_app::Registry;
    use talia_claude::settings::Places;
    use talia_kernel::testing::CountingUuids;
    use talia_prims::SystemClock;

    use super::*;

    const SCHEMA: &str = r#"{"type":"object","properties":{"subject":{"type":"string"},"body":{"type":"string"}},"required":["subject","body"],"additionalProperties":false}"#;

    /// Answers without the body, whatever its driver.
    struct Short(&'static str);

    #[async_trait]
    impl TextGenerator for Short {
        fn writes(&self, driver: &str) -> bool {
            driver == self.0
        }

        async fn ask(&self, _: &TextQuestion) -> Result<Value, String> {
            Ok(json!({ "subject": "Half of it" }))
        }
    }

    /// Upstream names whoever answered (`decodeJsonReply`'s callers).
    #[tokio::test]
    async fn an_answer_that_does_not_fit_names_who_gave_it() {
        let drivers = [
            ("codex", "Codex"),
            ("opencode", "OpenCode"),
            ("antigravity", "Antigravity"),
            ("pi", "Pi"),
            ("muse", "Muse"),
            ("acpRegistry", "ACP agent"),
        ];
        let claude = ClaudeTitles::new(
            talia_claude_cli::process_env(),
            Places {
                home: "/nowhere".into(),
                managed: "/nowhere".into(),
            },
            "/nowhere".into(),
            "/nowhere".into(),
            Arc::new(|_| Arc::new(talia_claude_cli::ProcessSpawner::default())),
            Arc::new(CountingUuids::default()),
        );
        let writers = Writers {
            claude,
            others: drivers
                .iter()
                .map(|(driver, _)| Arc::new(Short(driver)) as Arc<dyn TextGenerator>)
                .collect(),
            health: Health::of(&mut Registry::new()),
            clock: Arc::new(SystemClock::new()),
        };
        for (driver, name) in drivers {
            let question = TextQuestion {
                instance: json!({ "driver": driver }),
                selection: serde_json::from_value(json!({ "instanceId": "mine", "model": "m" }))
                    .unwrap(),
                project: None,
                cwd: "/nowhere".to_owned(),
                prompt: String::new(),
                attachments: Vec::new(),
                schema: SCHEMA,
                for_title: false,
            };
            let answer = writers.ask(&question).await;
            assert_eq!(
                answer,
                Err(format!("{name} returned invalid structured output."))
            );
        }
    }
}
