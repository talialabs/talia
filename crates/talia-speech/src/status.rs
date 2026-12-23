//! `SpeechService.currentStatus` and `listModels`: what dictation can do here.

use serde::Serialize;
use serde_json::Value;
use talia_contracts::{ServerSettings, SpeechAcceleration, SpeechModelUnloadTimeout};

use crate::catalog::{Catalog, Model};
use crate::recognizer::Recognizer;
use crate::slot::Slot;
use crate::store::Store;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Unsupported {
    supported: bool,
    reason: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Supported<'a> {
    supported: bool,
    state: &'static str,
    model_id: &'a str,
    model: &'a str,
    size: u64,
    supports_streaming: bool,
    supports_buffered_streaming: bool,
    supports_model_linking: bool,
    supports_stream_pcm16: bool,
    supports_concurrent_preparation: bool,
    supports_translation: bool,
    languages: &'a [String],
    supports_language_detection: bool,
    acceleration: SpeechAcceleration,
    benchmark_tier: &'static str,
    model_unload_timeout: SpeechModelUnloadTimeout,
    model_load_state: &'static str,
    gpu_devices: &'a [Value],
}

/// What the status and the list of models are made of.
pub(crate) struct Looked<'a> {
    pub settings: &'a ServerSettings,
    pub catalog: &'a Catalog,
    pub store: &'a Store,
    pub dictation: &'a Slot,
    pub recognizer: &'a Recognizer,
    /// The bytes of the engine that are still to be downloaded.
    pub engine: u64,
}

impl Looked<'_> {
    /// Whether `model` can be used: its file is here, and the engine that
    /// runs it. Without either it is offered for download, which fetches what
    /// is missing.
    fn installed(&self, model: &Model) -> bool {
        self.engine == 0 && self.store.is_ready(&model.file())
    }

    /// What getting `model` takes: its file, and the engine until it is here.
    fn size(&self, model: &Model) -> u64 {
        model.size + self.engine
    }
}

/// `unsupported` is why nothing here writes speech down, if nothing does.
pub(crate) fn status(
    looked: &Looked<'_>,
    unsupported: Option<String>,
    devices: &[Value],
) -> serde_json::Result<Value> {
    let model = looked.catalog.selected(&looked.settings.speech_model_id);
    let (Some(model), None) = (model, &unsupported) else {
        return serde_json::to_value(Unsupported {
            supported: false,
            reason: unsupported
                .unwrap_or_else(|| "voice transcription is not available".to_owned()),
        });
    };
    // `auto` is the CPU without a device, and where loading came to it.
    let tier = match &looked.settings.speech_acceleration {
        SpeechAcceleration::Cpu(_) => "cpu",
        SpeechAcceleration::Auto(_)
            if devices.is_empty() || looked.recognizer.auto_uses_cpu(&model.id) =>
        {
            "cpu"
        }
        SpeechAcceleration::Auto(_) | SpeechAcceleration::String(_) => "accelerated",
    };
    let ready = looked.installed(model);
    serde_json::to_value(Supported {
        supported: true,
        state: if looked.recognizer.is_transcribing() {
            "transcribing"
        } else if ready {
            "ready"
        } else {
            "missing-model"
        },
        model_id: &model.id,
        model: &model.name,
        size: looked.size(model),
        supports_streaming: model.supports_streaming,
        supports_buffered_streaming: true,
        supports_model_linking: true,
        supports_stream_pcm16: true,
        supports_concurrent_preparation: true,
        supports_translation: model.supports_translation,
        languages: &model.languages,
        supports_language_detection: model.supports_language_detection,
        acceleration: looked.settings.speech_acceleration.clone(),
        benchmark_tier: tier,
        model_unload_timeout: looked.settings.speech_model_unload_timeout,
        model_load_state: if looked.dictation.busy() || looked.recognizer.is_loading() {
            "busy"
        } else if looked.recognizer.is_loaded() {
            "loaded"
        } else {
            "unloaded"
        },
        gpu_devices: devices,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed<'a> {
    id: &'a str,
    name: &'a str,
    description: &'a str,
    size: u64,
    languages: &'a [String],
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
    downloaded: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    linked_from: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Models<'a> {
    models: Vec<Listed<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<bool>,
}

/// `paths` is whether the client may see where a linked model is.
pub(crate) fn models<'a>(looked: &Looked<'a>, benchmarks: bool, paths: bool) -> Models<'a> {
    let selected = looked.catalog.selected(&looked.settings.speech_model_id);
    let transfer = looked.dictation.transfer();
    let listed = |model: &'a Model| {
        let file = model.file();
        let ready = looked.installed(model);
        let downloading = transfer.as_ref().filter(|t| t.model == model.id);
        Listed {
            id: &model.id,
            name: &model.name,
            description: &model.description,
            size: match downloading {
                Some(transfer) => model.size + transfer.engine_size,
                None => looked.size(model),
            },
            languages: &model.languages,
            accuracy: 0,
            speed: 0,
            benchmark: benchmarks.then(|| model.wire_benchmark()),
            recommended: model.recommended,
            supports_streaming: model.supports_streaming,
            supports_language_detection: model.supports_language_detection,
            supports_translation: model.supports_translation,
            active: ready && selected.is_some_and(|selected| selected.id == model.id),
            state: match downloading {
                Some(transfer) if transfer.verifying() => "verifying",
                Some(_) => "downloading",
                None if ready => "installed",
                None => "downloadable",
            },
            downloaded: downloading.map(|transfer| transfer.downloaded()),
            linked_from: (ready && paths)
                .then(|| looked.store.linked_from(&file))
                .flatten(),
        }
    };
    Models {
        models: looked.catalog.models().iter().map(listed).collect(),
        cancelled: None,
    }
}
