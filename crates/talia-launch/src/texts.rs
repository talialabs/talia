//! The model that writes commit messages and change request texts for the git
//! menu (`TextGeneration.ts` with `sourceControlWriterModelSelection`). The
//! prompts are the asker's.

use std::sync::OnceLock;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Need, Registry, ServerOptions, Want};
use talia_kernel::{
    DriverList, Env, ModelQuestion, SettingsReader, SourceControlModel, TextGenerator, TextQuestion,
};

use crate::title::{Health, TitleError, Writers, writer};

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
    async fn answer(&self, question: ModelQuestion) -> Result<Value, TitleError> {
        let Some(settings) = self.settings.get() else {
            return Err(TitleError(
                "Settings are not available on this server yet.".to_owned(),
            ));
        };
        let settings = settings.current();
        let all =
            serde_json::to_value(&*settings).map_err(|error| TitleError(error.to_string()))?;
        let project = question.project_id.as_deref().unwrap_or_default();
        let own = "sourceControlWriterModelSelection";
        let writers = self.writers.get_or_init(|| {
            let (options, env) = (self.options.get(), self.env.get());
            Writers::of_this_server(options, env, self.drivers.get(), &self.health)
        });
        let writes = |driver: &str| writers.writes(driver);
        let writer = writer::choose(&settings, &all, project, Some(own), &writes)?;
        let asked = TextQuestion {
            instance: writer.instance,
            selection: writer.selection,
            cwd: question.cwd,
            prompt: question.prompt,
            attachments: Vec::new(),
            schema: question.schema,
            for_title: false,
        };
        writers.ask(&asked).await.map_err(TitleError)
    }
}

#[async_trait]
impl SourceControlModel for Texts {
    async fn ask(&self, question: ModelQuestion) -> Result<Value, String> {
        self.answer(question).await.map_err(|error| error.0)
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
    app.provides::<dyn SourceControlModel>(std::sync::Arc::new(texts));
}
