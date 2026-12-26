//! The model that writes commit messages and change request texts for the git
//! menu (`TextGeneration.ts` with `sourceControlWriterModelSelection`), and the
//! one that cleans up a dictation (`speechPostProcessingModelSelection`). The
//! prompts are the asker's.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Need, Registry, ServerOptions, Want};
use talia_contracts::ServerSettings;
use talia_kernel::{
    DriverList, Env, GuideAnswer, GuideQuestion, ModelQuestion, ProviderSnapshot, ReportModel,
    ReviewGuideModel, SettingsReader, SourceControlModel, TextGenerator, TextQuestion,
    TranscriptCleanup,
};
use talia_model::ModelSelection;

use crate::title::{Health, TitleError, Writers, invalid, writer};

/// `TranscriptionPostProcessingOutput`.
const CLEANED: &str = r#"{"type":"object","properties":{"transcription":{"type":"string"}},"required":["transcription"],"additionalProperties":false}"#;
/// `TRANSCRIPTION_JSON_REPLY_INSTRUCTION`, for a model that is not held to the
/// schema (`enforcesOutputSchema`).
const REPLY_WITH_JSON: &str = r#"Return only a JSON object with a single "transcription" string containing the cleaned transcript. This response format overrides any output-format instructions above. Do not include Markdown fences or commentary."#;

/// The fields of a report about talia. All are asked for, as Codex wants it.
const REPORT: &str = r#"{"type":"object","properties":{"kind":{"type":"string"},"place":{"type":"string"},"title":{"type":"string"},"happened":{"type":"string"},"steps":{"type":"string"},"more":{"type":"string"},"same_as":{"type":["integer","null"]}},"required":["kind","place","title","happened","steps","more","same_as"],"additionalProperties":false}"#;

/// Asks the model of the settings.
struct Texts {
    settings: Want<dyn SettingsReader>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    drivers: Need<DriverList>,
    health: Health,
    writers: OnceLock<Writers>,
}

impl Texts {
    /// The model that writes what `own` is the setting for, and who can ask it.
    fn writer(&self, project: &str, own: &str) -> Result<(&Writers, writer::Writer), TitleError> {
        let Some(settings) = self.settings.get() else {
            return Err(TitleError(
                "Settings are not available on this server yet.".to_owned(),
            ));
        };
        let settings = settings.current();
        let all =
            serde_json::to_value(&*settings).map_err(|error| TitleError(error.to_string()))?;
        let writers = self.writers();
        let writes = |driver: &str| writers.writes(driver);
        let writer = writer::choose(&settings, &all, project, Some(own), &writes)?;
        Ok((writers, writer))
    }

    async fn answer(&self, question: ModelQuestion) -> Result<Value, TitleError> {
        let project = question.project_id.as_deref().unwrap_or_default();
        let (writers, writer) = self.writer(project, "sourceControlWriterModelSelection")?;
        let asked = TextQuestion {
            instance: writer.instance,
            selection: writer.selection,
            project: question.project_id,
            cwd: question.cwd,
            prompt: question.prompt,
            attachments: Vec::new(),
            schema: question.schema,
            for_title: false,
        };
        writers.ask(&asked).await.map_err(TitleError)
    }

    async fn cleaned(&self, cwd: String, prompt: String) -> Result<String, TitleError> {
        let (writers, writer) = self.writer("", "speechPostProcessingModelSelection")?;
        let named = writer.instance["driver"].as_str();
        let driver = named.unwrap_or(writer.selection.instance_id.as_str());
        let prompt = if matches!(driver, "claudeAgent" | "codex") {
            prompt
        } else {
            format!("{prompt}\n\n{REPLY_WITH_JSON}")
        };
        let asked = TextQuestion {
            instance: writer.instance,
            selection: writer.selection,
            project: None,
            cwd,
            prompt,
            attachments: Vec::new(),
            schema: CLEANED,
            for_title: false,
        };
        let answer = writers.ask(&asked).await.map_err(TitleError)?;
        let text = answer.get("transcription").and_then(Value::as_str);
        Ok(text.ok_or_else(|| invalid(&asked))?.to_owned())
    }
}

impl Texts {
    fn writers(&self) -> &Writers {
        self.writers.get_or_init(|| {
            let (options, env) = (self.options.get(), self.env.get());
            Writers::of_this_server(options, env, self.drivers.get(), &self.health)
        })
    }

    /// The settings, typed and as they are written, and the providers as last
    /// checked.
    fn now(&self) -> Result<(Arc<ServerSettings>, Value, Vec<ProviderSnapshot>), TitleError> {
        let Some(settings) = self.settings.get() else {
            return Err(TitleError(
                "Settings are not available on this server yet.".to_owned(),
            ));
        };
        let settings = settings.current();
        let all =
            serde_json::to_value(&*settings).map_err(|error| TitleError(error.to_string()))?;
        let providers = self.health.providers.get();
        let providers = providers.map(|it| it.current()).unwrap_or_default();
        Ok((settings, all, providers))
    }

    async fn guide(&self, question: GuideQuestion) -> Result<GuideAnswer, TitleError> {
        let (settings, all, providers) = self.now()?;
        let project = question.project_id.as_str();
        let now = self.env.get().clock.now_millis();
        let selection = &question.selection;
        let writer = writer::guide_writer(&settings, &all, &providers, project, selection, now)?;
        let asked = TextQuestion {
            instance: writer.instance,
            selection: writer.selection,
            project: Some(project.to_owned()),
            cwd: question.cwd.display().to_string(),
            prompt: question.prompt,
            attachments: Vec::new(),
            schema: question.schema,
            for_title: false,
        };
        let driver = asked.instance["driver"].as_str();
        let driver = driver.unwrap_or(asked.selection.instance_id.as_str());
        let by = if driver == "codex" { "Codex" } else { "Claude" };
        let answer = self.writers().investigate(&asked, &question.project_cwd);
        let value = answer.await.map_err(TitleError)?;
        Ok(GuideAnswer { value, by })
    }
}

#[async_trait]
impl ReportModel for Texts {
    async fn write(&self, selection: ModelSelection, prompt: String) -> Result<Value, String> {
        let (settings, all, _) = self.now().map_err(|error| error.0)?;
        let id = selection.instance_id.as_str();
        // A model API has its own switch.
        if all["textGenerators"].get(id).is_none()
            && !talia_rules::resolve_project_provider_instance_enabled(&settings, None, id)
        {
            return Err("This provider is off. Turn it on in Settings → Providers.".to_owned());
        }
        // No project's folder: it could have instructions for agents.
        let folder = tempfile::Builder::new().prefix("talia-report-").tempdir();
        let folder = folder.map_err(|_| "Failed to make a folder for the report.".to_owned())?;
        let asked = TextQuestion {
            instance: all["providerInstances"]
                .get(id)
                .cloned()
                .unwrap_or(Value::Null),
            selection,
            project: None,
            cwd: folder.path().display().to_string(),
            prompt,
            attachments: Vec::new(),
            schema: REPORT,
            for_title: false,
        };
        self.writers().ask_without_tools(&asked).await
    }
}

#[async_trait]
impl ReviewGuideModel for Texts {
    async fn chosen(&self, project_id: &str) -> Result<ModelSelection, String> {
        let (settings, all, providers) = self.now().map_err(|error| error.0)?;
        let writers = self.writers();
        let writes = |driver: &str| writers.writes(driver);
        writer::guide_model(&settings, &all, &providers, project_id, &writes)
            .map_err(|error| error.0)
    }

    async fn write(&self, question: GuideQuestion) -> Result<GuideAnswer, String> {
        self.guide(question).await.map_err(|error| error.0)
    }
}

#[async_trait]
impl SourceControlModel for Texts {
    async fn ask(&self, question: ModelQuestion) -> Result<Value, String> {
        self.answer(question).await.map_err(|error| error.0)
    }

    fn claude_writes(&self, project_id: Option<&str>) -> bool {
        let project = project_id.unwrap_or_default();
        let chosen = self.writer(project, "sourceControlWriterModelSelection");
        chosen.is_ok_and(|(_, writer)| writer.is_claude())
    }
}

#[async_trait]
impl TranscriptCleanup for Texts {
    async fn clean(&self, cwd: String, prompt: String) -> Result<String, String> {
        self.cleaned(cwd, prompt).await.map_err(|error| error.0)
    }
}

pub(crate) fn register(app: &mut Registry) {
    let texts = Texts {
        settings: app.wants(),
        options: app.needs(),
        env: app.needs(),
        drivers: app.needs(),
        health: crate::title::Health::of(app),
        writers: OnceLock::new(),
    };
    let texts = Arc::new(texts);
    app.provides::<dyn SourceControlModel>(Arc::clone(&texts) as Arc<dyn SourceControlModel>);
    app.provides::<dyn ReportModel>(Arc::clone(&texts) as Arc<dyn ReportModel>);
    app.provides::<dyn ReviewGuideModel>(Arc::clone(&texts) as Arc<dyn ReviewGuideModel>);
    app.provides::<dyn TranscriptCleanup>(texts);
}
