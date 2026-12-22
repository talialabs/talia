//! The dictation models (`model.ts`). `catalog.json` is upstream's file,
//! copied as it is.

use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value};

/// `DEFAULT_SPEECH_MODEL_ID`.
pub(crate) const DEFAULT_MODEL_ID: &str = "handy-computer/parakeet-unified-en-0.6b-gguf";

/// A file an earlier catalog installed under an id; it stays usable.
pub(crate) struct Superseded {
    pub size: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub filename: String,
    pub size: u64,
    pub languages: Vec<String>,
    benchmark: Benchmark,
    pub recommended: bool,
    pub supports_streaming: bool,
    pub supports_language_detection: bool,
    pub supports_translation: bool,
    #[serde(skip)]
    pub superseded: Vec<Superseded>,
}

#[derive(Deserialize)]
struct Benchmark {
    accuracy: Value,
    #[serde(rename = "secondsPer30s")]
    seconds: Map<String, Value>,
}

impl Model {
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
struct Catalog {
    models: Vec<Model>,
}

static MODELS: LazyLock<Vec<Model>> = LazyLock::new(|| {
    // The file is part of the program; a test reads it.
    let mut models = serde_json::from_str::<Catalog>(include_str!("catalog.json"))
        .map_or_else(|_| Vec::new(), |catalog| catalog.models);
    for model in &mut models {
        // Revision 5eaf945c, which catalogs installed before a newer upstream
        // revision.
        if model.id == "handy-computer/whisper-large-v3-turbo-gguf" {
            model.superseded = vec![Superseded { size: 886_381_760 }];
        }
    }
    models
});

pub(crate) fn models() -> &'static [Model] {
    &MODELS
}

pub(crate) fn get(id: &str) -> Option<&'static Model> {
    models().iter().find(|model| model.id == id)
}

/// The model the settings select: the default for one that is not in the
/// catalog.
pub(crate) fn selected(id: &str) -> Option<&'static Model> {
    get(id).or_else(|| get(DEFAULT_MODEL_ID))
}
