//! `SpeechService.currentStatus` and `listModels`: what dictation can do here.

use serde::Serialize;
use serde_json::Value;
use talia_contracts::{ServerSettings, SpeechAcceleration, SpeechModelUnloadTimeout};

use crate::catalog::{self, Model};
use crate::store::Store;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Unsupported {
    supported: bool,
    reason: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Supported {
    supported: bool,
    state: &'static str,
    model_id: &'static str,
    model: &'static str,
    size: u64,
    supports_streaming: bool,
    supports_buffered_streaming: bool,
    supports_model_linking: bool,
    supports_stream_pcm16: bool,
    supports_concurrent_preparation: bool,
    supports_translation: bool,
    languages: &'static [String],
    supports_language_detection: bool,
    acceleration: SpeechAcceleration,
    benchmark_tier: &'static str,
    model_unload_timeout: SpeechModelUnloadTimeout,
    model_load_state: &'static str,
    gpu_devices: [Value; 0],
}

/// `unsupported` is why nothing here writes speech down, if nothing does.
pub(crate) fn status(
    settings: &ServerSettings,
    store: &Store,
    unsupported: Option<String>,
) -> serde_json::Result<Value> {
    let model = catalog::selected(&settings.speech_model_id);
    let (Some(model), None) = (model, &unsupported) else {
        return serde_json::to_value(Unsupported {
            supported: false,
            reason: unsupported
                .unwrap_or_else(|| "voice transcription is not available".to_owned()),
        });
    };
    // No engine, so no graphics devices: `auto` is the CPU.
    let tier = match &settings.speech_acceleration {
        SpeechAcceleration::Cpu(_) | SpeechAcceleration::Auto(_) => "cpu",
        SpeechAcceleration::String(_) => "accelerated",
    };
    serde_json::to_value(Supported {
        supported: true,
        state: if store.is_ready(model) {
            "ready"
        } else {
            "missing-model"
        },
        model_id: &model.id,
        model: &model.name,
        size: model.size,
        supports_streaming: model.supports_streaming,
        supports_buffered_streaming: true,
        supports_model_linking: true,
        supports_stream_pcm16: true,
        supports_concurrent_preparation: true,
        supports_translation: model.supports_translation,
        languages: &model.languages,
        supports_language_detection: model.supports_language_detection,
        acceleration: settings.speech_acceleration.clone(),
        benchmark_tier: tier,
        model_unload_timeout: settings.speech_model_unload_timeout,
        model_load_state: "unloaded",
        gpu_devices: [],
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    size: u64,
    languages: &'static [String],
    accuracy: u8,
    speed: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    benchmark: Option<Value>,
    recommended: bool,
    supports_streaming: bool,
    supports_language_detection: bool,
    supports_translation: bool,
    active: bool,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    linked_from: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Models {
    models: Vec<Listed>,
}

/// `paths` is whether the client may see where a linked model is.
pub(crate) fn models(
    settings: &ServerSettings,
    store: &Store,
    benchmarks: bool,
    paths: bool,
) -> Models {
    let selected = catalog::selected(&settings.speech_model_id);
    let listed = |model: &'static Model| {
        let ready = store.is_ready(model);
        Listed {
            id: &model.id,
            name: &model.name,
            description: &model.description,
            size: model.size,
            languages: &model.languages,
            accuracy: 0,
            speed: 0,
            benchmark: benchmarks.then(|| model.wire_benchmark()),
            recommended: model.recommended,
            supports_streaming: model.supports_streaming,
            supports_language_detection: model.supports_language_detection,
            supports_translation: model.supports_translation,
            active: ready && selected.is_some_and(|selected| selected.id == model.id),
            state: if ready { "installed" } else { "downloadable" },
            linked_from: (ready && paths).then(|| store.linked_from(model)).flatten(),
        }
    };
    Models {
        models: catalog::models().iter().map(listed).collect(),
    }
}
