//! The clean-up of a dictation by a model: the prompt the model gets and the
//! text that comes back are upstream's (`../upstream/cleanup.json`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Feature, Registry};
use talia_kernel::TranscriptCleanup;
use talia_speech::SpeechFeature;

use crate::server::Server;

const EXPECTED: &str = include_str!("../upstream/cleanup.json");
const PATH: &str = "/api/voice/post-process";

/// What the model is told to answer, and what it was asked.
#[derive(Default)]
struct Heard {
    answer: Option<Result<String, String>>,
    prompt: Option<String>,
    folder: Option<PathBuf>,
}

#[derive(Clone, Default)]
struct Model(Arc<Mutex<Heard>>);

impl Model {
    fn heard(&self) -> std::sync::MutexGuard<'_, Heard> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl TranscriptCleanup for Model {
    async fn clean(&self, cwd: String, prompt: String) -> Result<String, String> {
        let mut heard = self.heard();
        let folder = PathBuf::from(cwd);
        let empty = std::fs::read_dir(&folder).is_ok_and(|mut entries| entries.next().is_none());
        heard.folder = empty.then_some(folder);
        heard.prompt = Some(prompt);
        heard.answer.clone().unwrap_or_else(|| Ok(String::new()))
    }
}

impl Feature for Model {
    fn name(&self) -> &'static str {
        "model"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn TranscriptCleanup>(Arc::new(self.clone()));
    }
}

fn server(model: &Model) -> anyhow::Result<Server> {
    let env = talia_kernel::testing::env();
    Server::beside(SpeechFeature::default(), env, &[model])
}

#[tokio::test]
async fn asks_the_model_and_answers_as_upstream_does() -> anyhow::Result<()> {
    let model = Model::default();
    let server = server(&model)?;
    let expected = talia_json::parse(EXPECTED)?;
    let cases = expected.as_array().map_or(&[][..], Vec::as_slice);
    assert_eq!(cases.len(), 12);
    for case in cases {
        let name = case["name"].as_str().unwrap_or_default();
        {
            let mut heard = model.heard();
            *heard = Heard::default();
            heard.answer = Some(Ok(case["answer"].as_str().unwrap_or_default().to_owned()));
        }
        let request = case["request"].as_str().unwrap_or_default();
        let body = Some(("application/json", request.as_bytes().to_vec()));
        let (status, _, body) = server.call("POST", PATH, Some("full"), body).await?;
        assert_eq!(status, 200, "{name}");
        let body: Value = serde_json::from_slice(&body)?;
        assert_eq!(body["text"], case["text"], "{name}");
        let heard = model.heard();
        assert_eq!(heard.prompt.as_deref(), case["prompt"].as_str(), "{name}");
        if heard.prompt.is_some() {
            // It ran in an empty folder of its own, gone by now.
            let folder = heard.folder.as_deref();
            assert!(folder.is_some_and(|folder| !folder.exists()), "{name}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn says_what_the_model_says_when_it_cannot_write() -> anyhow::Result<()> {
    let model = Model::default();
    model.heard().answer = Some(Err("No provider is available.".to_owned()));
    let server = server(&model)?;
    let expected = talia_json::parse(EXPECTED)?;
    let request = expected[0]["request"].as_str().unwrap_or_default();
    let body = Some(("application/json", request.as_bytes().to_vec()));
    let (status, _, body) = server.call("POST", PATH, Some("full"), body).await?;
    let body: Value = serde_json::from_slice(&body)?;
    assert_eq!(status, 500);
    assert_eq!(body["_tag"], "EnvironmentInternalError");
    assert_eq!(body["detail"], "No provider is available.");
    Ok(())
}
