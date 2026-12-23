//! The dictation models (`model.ts`). `catalog.json` is upstream's file,
//! copied as it is.

use std::sync::{Arc, LazyLock};

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::store::ModelFile;

/// `DEFAULT_SPEECH_MODEL_ID`.
pub(crate) const DEFAULT_MODEL_ID: &str = "handy-computer/parakeet-unified-en-0.6b-gguf";

/// The model that finds speech among silence (`silero.ts`), fetched with a
/// dictation model.
pub(crate) fn silero() -> ModelFile {
    ModelFile {
        id: "handy-computer/silero-vad-v6.2-gguf".to_owned(),
        filename: "silero-vad-v6.2-F32.gguf".to_owned(),
        revision: "97bbd75179f535e4708bccdf61e9278b8b60dfc7".to_owned(),
        size: 1_241_056,
        sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6".to_owned(),
        url: None,
        superseded: Vec::new(),
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub filename: String,
    pub revision: String,
    pub size: u64,
    pub sha256: String,
    pub languages: Vec<String>,
    benchmark: Benchmark,
    pub recommended: bool,
    pub supports_streaming: bool,
    pub supports_language_detection: bool,
    pub supports_translation: bool,
    #[serde(skip)]
    pub superseded: Vec<(u64, String)>,
}

#[derive(Clone, Deserialize)]
struct Benchmark {
    accuracy: Value,
    #[serde(rename = "secondsPer30s")]
    seconds: Map<String, Value>,
}

impl Model {
    /// The file that holds it.
    pub(crate) fn file(&self) -> ModelFile {
        ModelFile {
            id: self.id.clone(),
            filename: self.filename.clone(),
            revision: self.revision.clone(),
            size: self.size,
            sha256: self.sha256.clone(),
            url: None,
            superseded: self.superseded.clone(),
        }
    }

    /// The benchmark as the wire has it for older clients: the accelerated time
    /// alone, the CPU's beside it.
    pub(crate) fn wire_benchmark(&self) -> Value {
        let mut wire = Map::new();
        wire.insert("accuracy".to_owned(), self.benchmark.accuracy.clone());
        let seconds = |key: &str| self.benchmark.seconds.get(key).cloned();
        let accelerated = seconds("accelerated").unwrap_or(Value::Null);
        wire.insert("secondsPer30s".to_owned(), accelerated);
        if let Some(cpu) = seconds("cpu") {
            wire.insert("cpuSecondsPer30s".to_owned(), cpu);
        }
        Value::Object(wire)
    }
}

#[derive(Deserialize)]
struct File {
    models: Vec<Model>,
}

fn parse(json: &str) -> Vec<Model> {
    let mut models =
        serde_json::from_str::<File>(json).map_or_else(|_| Vec::new(), |file| file.models);
    for model in &mut models {
        // Revision 5eaf945c, which catalogs installed before a newer upstream
        // revision.
        if model.id == "handy-computer/whisper-large-v3-turbo-gguf" {
            let sha256 = "b2e30cc286bc9f3aba4db9099fc7403543497c05ce7100d0d83091ddfd25a183";
            model.superseded = vec![(886_381_760, sha256.to_owned())];
        }
    }
    models
}

// The file is part of the program; a test reads it.
static MODELS: LazyLock<Arc<Vec<Model>>> =
    LazyLock::new(|| Arc::new(parse(include_str!("catalog.json"))));

/// The dictation models offered.
#[derive(Clone)]
pub(crate) struct Catalog(Arc<Vec<Model>>);

impl Default for Catalog {
    fn default() -> Self {
        Self(Arc::clone(&MODELS))
    }
}

impl Catalog {
    /// Models of a test, written as `catalog.json` is.
    pub(crate) fn of(json: &str) -> Self {
        Self(Arc::new(parse(json)))
    }

    pub(crate) fn models(&self) -> &[Model] {
        &self.0
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Model> {
        self.models().iter().find(|model| model.id == id)
    }

    /// The model the settings select: the default for one that is not in the
    /// catalog.
    pub(crate) fn selected(&self, id: &str) -> Option<&Model> {
        let chosen = self.get(id).or_else(|| self.get(DEFAULT_MODEL_ID));
        chosen.or_else(|| self.models().first())
    }
}
