//! The models that read aloud on this machine (`LocalSpeechSynthesis.ts`), as
//! upstream lists them where none is installed. `local_synthesis.json` is taken
//! from upstream's answer by `tests/upstream/record.sh`.

use std::sync::LazyLock;

use serde_json::{Map, Value, json};

use crate::platform;

/// `WORD_TIMING_MODEL_ID`.
pub(crate) const WORD_TIMING_MODEL_ID: &str = "word-timing";

static DATA: LazyLock<Value> = LazyLock::new(|| {
    // The file is part of the program; a test reads it.
    serde_json::from_str(include_str!("local_synthesis.json")).unwrap_or_default()
});

fn models() -> &'static [Value] {
    DATA["models"].as_array().map_or(&[], Vec::as_slice)
}

/// Whether `id` is a local model.
pub(crate) fn knows(id: &str) -> bool {
    id == WORD_TIMING_MODEL_ID || models().iter().any(|model| model["id"] == id)
}

/// An install that is still to be done: its files and the engine.
fn downloadable(files: u64) -> Value {
    let size = files + platform::synthesis_runtime_size().unwrap_or(0);
    json!({ "state": "downloadable", "size": size })
}

/// The install of the model that times words, where there is an engine for it.
pub(crate) fn word_timing() -> Option<Value> {
    platform::synthesis_runtime_size()?;
    Some(downloadable(DATA["wordTimingFiles"].as_u64().unwrap_or(0)))
}

/// Why no model runs here, if none does.
fn unavailable() -> Option<String> {
    platform::synthesis_runtime_size().is_none().then(|| {
        format!(
            "Local speech models are not available on {}-{}.",
            platform::os(),
            platform::arch()
        )
    })
}

fn model(data: &Value) -> Value {
    let mut listed = Map::new();
    let install = downloadable(data["files"].as_u64().unwrap_or(0));
    for (key, value) in data.as_object().into_iter().flatten() {
        match key.as_str() {
            "files" => {}
            "speedAppliedByProvider" => {
                listed.insert("install".to_owned(), install.clone());
                listed.insert(key.clone(), value.clone());
            }
            _ => {
                listed.insert(key.clone(), value.clone());
            }
        }
    }
    if !listed.contains_key("install") {
        listed.insert("install".to_owned(), install);
    }
    Value::Object(listed)
}

/// `GET /api/voice/synthesis/local/models`.
pub(crate) fn catalog() -> Value {
    let mut catalog = DATA["catalog"].as_object().cloned().unwrap_or_default();
    if let Some(timing) = word_timing() {
        catalog.insert("wordTimingModel".to_owned(), timing);
    }
    if let Some(reason) = unavailable() {
        catalog.insert("error".to_owned(), reason.into());
    }
    let listed = models().iter().map(model).collect::<Vec<_>>();
    catalog.insert("models".to_owned(), listed.into());
    Value::Object(catalog)
}
