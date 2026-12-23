//! The models that read aloud on this machine (`LocalSpeechSynthesis.ts`): what
//! is offered, and what of it is installed. `local_synthesis.json` is taken
//! from upstream's answer by `tests/upstream/record.sh`, and `local_files.json`
//! from upstream's list of the files each model is made of.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::engine::install::{Engine, Installer};
use crate::fetch::{Fetcher, Progress};
use crate::platform;
use crate::slot::{Outcome, Transfer};
use crate::store::{ModelFile, Store};

/// `WORD_TIMING_MODEL_ID`.
pub(crate) const WORD_TIMING_MODEL_ID: &str = "word-timing";

static LISTING: LazyLock<Value> = LazyLock::new(|| {
    // The file is part of the program; a test reads it.
    serde_json::from_str(include_str!("local_synthesis.json")).unwrap_or_default()
});

static FILES: LazyLock<Arc<Files>> =
    LazyLock::new(|| Arc::new(parse(include_str!("local_files.json"))));

#[derive(Default, Deserialize)]
struct Files {
    aligner: Option<FileData>,
    models: Vec<Definition>,
}

#[derive(Clone, Deserialize)]
struct FileData {
    id: String,
    revision: String,
    filename: String,
    size: u64,
    sha256: String,
    url: Option<String>,
}

impl FileData {
    fn file(&self) -> ModelFile {
        ModelFile {
            id: self.id.clone(),
            filename: self.filename.clone(),
            revision: self.revision.clone(),
            size: self.size,
            sha256: self.sha256.clone(),
            url: self.url.clone(),
            superseded: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
struct Clip {
    file: FileData,
    #[serde(default)]
    text: String,
}

/// A voice of a model.
#[derive(Deserialize)]
pub(crate) struct Voice {
    #[serde(default)]
    id: String,
    file: Option<FileData>,
    clip: Option<Clip>,
}

impl Voice {
    /// The file a voice is read from.
    pub(crate) fn file(&self) -> Option<ModelFile> {
        let file = self.file.as_ref();
        let file = file.or_else(|| self.clip.as_ref().map(|clip| &clip.file));
        file.map(FileData::file)
    }

    /// Whether the voice is a recording the model imitates.
    pub(crate) fn is_clip(&self) -> bool {
        self.clip.is_some()
    }
}

/// A local model, as `LOCAL_SYNTHESIS_MODELS` has it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Definition {
    id: String,
    file: FileData,
    voices: Vec<Voice>,
    espeak_data: Option<FileData>,
    #[serde(default)]
    applies_speed: bool,
    takes_language: Option<bool>,
    voice_option: Option<bool>,
    clip_text: Option<String>,
    #[serde(default)]
    options: Map<String, Value>,
    #[serde(default)]
    speakable: bool,
}

/// What stands for a voice where a model lists none.
static NO_VOICE: Voice = Voice {
    id: String::new(),
    file: None,
    clip: None,
};

impl Definition {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The model itself.
    pub(crate) fn file(&self) -> ModelFile {
        self.file.file()
    }

    pub(crate) fn espeak_data(&self) -> Option<ModelFile> {
        self.espeak_data.as_ref().map(FileData::file)
    }

    /// The voice `id`, or the first.
    pub(crate) fn voice(&self, id: &str) -> &Voice {
        let named = self.voices.iter().find(|voice| voice.id == id);
        named.or(self.voices.first()).unwrap_or(&NO_VOICE)
    }

    /// Whether a request may name a language.
    pub(crate) fn takes_language(&self) -> bool {
        self.takes_language != Some(false)
    }

    /// Whether the text is cleaned before it is read (`supertonicText`).
    pub(crate) fn speakable(&self) -> bool {
        self.speakable
    }

    /// The request's options for the voice `id`, whose file is at `path`.
    pub(crate) fn options(&self, id: &str, path: Option<&Path>, speed: f64) -> Value {
        let voice = self.voice(id);
        let mut options = self.options.clone();
        match &voice.clip {
            Some(clip) => {
                if let Some(key) = &self.clip_text {
                    options.insert(key.clone(), clip.text.clone().into());
                }
            }
            None => match path {
                Some(path) => {
                    let path = path.to_string_lossy().into_owned();
                    options.insert("voice_embedding_file".to_owned(), path.into());
                }
                None if self.voice_option != Some(false) => {
                    options.insert("voice_id".to_owned(), voice.id.clone().into());
                }
                None => {}
            },
        }
        if self.applies_speed {
            // `String(speed)`.
            let speed = talia_json::stringify(&json!(speed));
            options.insert("speed".to_owned(), speed.into());
        }
        Value::Object(options)
    }

    /// `modelFiles`.
    fn files(&self) -> Vec<ModelFile> {
        let embeddings = self.voices.iter().filter_map(|voice| voice.file.as_ref());
        let clips = self.voices.iter().filter_map(|voice| voice.clip.as_ref());
        let all = std::iter::once(&self.file)
            .chain(embeddings)
            .chain(clips.map(|clip| &clip.file))
            .chain(&self.espeak_data);
        all.map(FileData::file).collect()
    }
}

fn parse(json: &str) -> Files {
    serde_json::from_str(json).unwrap_or_default()
}

/// The local models offered, with their files.
#[derive(Clone)]
pub(crate) struct LocalModels(Arc<Files>);

impl Default for LocalModels {
    fn default() -> Self {
        Self(Arc::clone(&FILES))
    }
}

fn total(files: &[ModelFile]) -> u64 {
    files.iter().map(|file| file.size).sum()
}

impl LocalModels {
    /// Models of a test, written as `local_files.json` is.
    pub(crate) fn of(json: &str) -> Self {
        Self(Arc::new(parse(json)))
    }

    /// The model `id`; an empty name means the first.
    pub(crate) fn definition(&self, id: &str) -> Option<&Definition> {
        if id.is_empty() {
            return self.0.models.first();
        }
        self.0.models.iter().find(|model| model.id == id)
    }

    fn aligner(&self) -> Option<ModelFile> {
        self.0.aligner.as_ref().map(FileData::file)
    }

    /// Every file of every voice, in upstream's order.
    pub(crate) fn all_files(&self) -> Vec<ModelFile> {
        self.0.models.iter().flat_map(Definition::files).collect()
    }

    /// The model the linked files `linked` belong to, by the model file first:
    /// ids name repositories, which several models share.
    pub(crate) fn owner(&self, linked: &[String]) -> Option<String> {
        let is = |file: &ModelFile| linked.contains(&file.filename);
        let mut owners = self.0.models.iter().filter(|m| m.files().iter().any(is));
        let first = owners.next()?;
        let mut owners = std::iter::once(first).chain(owners);
        let owner = owners.find(|m| is(&m.file.file())).unwrap_or(first);
        Some(owner.id.clone())
    }

    /// Removes the files of `id` that no other installed model reads.
    pub(crate) fn remove(
        &self,
        store: &Store,
        id: &str,
        files: &[ModelFile],
    ) -> std::io::Result<()> {
        let others = self.0.models.iter().filter(|model| model.id != id);
        let installed = others.filter(|model| store.is_ready(&model.file.file()));
        let shared = installed
            .flat_map(Definition::files)
            .map(|file| file.filename)
            .collect::<std::collections::HashSet<_>>();
        for file in files.iter().filter(|file| !shared.contains(&file.filename)) {
            store.remove(file)?;
        }
        Ok(())
    }

    /// Whether the model `id` turns text into sounds with eSpeak's data.
    pub(crate) fn speaks_through_espeak(&self, id: &str) -> bool {
        self.definition(id)
            .is_some_and(|model| model.espeak_data.is_some())
    }

    /// Whether an installed model does.
    pub(crate) fn any_espeak(&self, store: &Store) -> bool {
        let mut models = self.0.models.iter().filter(|m| m.espeak_data.is_some());
        models.any(|model| store.is_ready(&model.file.file()))
    }

    /// Whether a voice or the word timing model is installed.
    pub(crate) fn any_installed(&self, store: &Store) -> bool {
        let voices = self.0.models.iter().map(|model| model.file.file());
        voices
            .chain(self.aligner())
            .any(|file| store.is_ready(&file))
    }

    /// The files of the model `id`.
    pub(crate) fn files(&self, id: &str) -> Option<Vec<ModelFile>> {
        if id == WORD_TIMING_MODEL_ID {
            return self.aligner().map(|file| vec![file]);
        }
        self.definition(id).map(Definition::files)
    }
}

/// The library models run on, where this machine has one.
#[derive(Clone)]
pub(crate) struct Runtime {
    pub engine: Engine,
    /// The library in the engine's folder.
    pub library: &'static str,
    /// The backend it is asked for first.
    pub backend: &'static str,
}

impl Runtime {
    pub(crate) fn ready(&self) -> bool {
        self.engine.installed() && self.engine.root().join(self.library).is_file()
    }

    /// What there is to download of it.
    fn missing(&self) -> u64 {
        if self.ready() { 0 } else { self.engine.size() }
    }
}

/// What the list of local models is made of.
pub(crate) struct Looked<'a> {
    pub models: &'a LocalModels,
    pub store: &'a Store,
    pub runtime: Option<&'a Runtime>,
    pub transfer: Option<Transfer>,
    /// Why no model runs here, if none does.
    pub unavailable: Option<String>,
    /// Whether the client may see where a linked model is.
    pub paths: bool,
}

impl Looked<'_> {
    /// `installOf`: `linked` is the file whose outside source an installed
    /// model reports.
    fn install(&self, id: &str, files: &[ModelFile], linked: Option<&ModelFile>) -> Value {
        if let Some(transfer) = self.transfer.as_ref().filter(|t| t.model == id) {
            let state = if transfer.verifying() {
                "verifying"
            } else {
                "downloading"
            };
            let size = transfer.size.load(Ordering::Relaxed);
            return json!({ "state": state, "size": size, "downloaded": transfer.downloaded() });
        }
        let runtime = self.runtime.map_or(0, Runtime::missing);
        let missing = files.iter().filter(|file| !self.store.is_ready(file));
        let missing = missing.cloned().collect::<Vec<_>>();
        if self.runtime.is_some() && runtime == 0 && missing.is_empty() {
            let mut install = json!({ "state": "installed", "size": total(files) });
            let from = linked.filter(|_| self.paths);
            if let Some(from) = from.and_then(|file| self.store.linked_from(file)) {
                install["linkedFrom"] = from.into();
            }
            return install;
        }
        json!({ "state": "downloadable", "size": total(&missing) + runtime })
    }

    /// The install of the model that times words, where there is an engine for
    /// it.
    pub(crate) fn word_timing(&self) -> Option<Value> {
        self.runtime?;
        let aligner = self.models.aligner()?;
        Some(self.install(WORD_TIMING_MODEL_ID, std::slice::from_ref(&aligner), None))
    }

    fn model(&self, data: &Value) -> Option<Value> {
        let definition = self.models.definition(data["id"].as_str()?)?;
        let files = definition.files();
        let primary = definition.file.file();
        let install = self.install(&definition.id, &files, Some(&primary));
        let mut listed = Map::new();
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
        Some(Value::Object(listed))
    }

    /// `GET /api/voice/synthesis/local/models`.
    pub(crate) fn catalog(&self) -> Value {
        let mut catalog = LISTING["catalog"].as_object().cloned().unwrap_or_default();
        if let Some(timing) = self.word_timing() {
            catalog.insert("wordTimingModel".to_owned(), timing);
        }
        if let Some(reason) = &self.unavailable {
            catalog.insert("error".to_owned(), reason.clone().into());
        }
        let listed = LISTING["models"].as_array().map_or(&[][..], Vec::as_slice);
        let listed = listed.iter().filter_map(|model| self.model(model));
        catalog.insert("models".to_owned(), listed.collect::<Vec<_>>().into());
        Value::Object(catalog)
    }
}

/// Everything a download needs.
pub(crate) struct Job {
    pub store: Store,
    pub files: Vec<ModelFile>,
    pub runtime: Runtime,
    pub installer: Arc<Installer>,
    pub fetcher: Arc<Fetcher>,
}

impl Job {
    /// The bytes it takes to install the runtime.
    pub(crate) fn runtime_size(&self) -> u64 {
        self.runtime.missing()
    }

    /// The runtime, then the files.
    pub(crate) async fn run(self, transfer: Transfer) -> Outcome {
        let failed =
            |error: crate::fetch::FetchError| Outcome::Failed(error.detail(), error.to_string());
        let missing = self.files.iter().map(|file| !self.store.is_ready(file));
        let missing = missing.collect::<Vec<_>>();
        let counted = self
            .files
            .iter()
            .zip(&missing)
            .filter(|(_, missing)| **missing);
        let size = transfer.engine_size + counted.map(|(file, _)| file.size).sum::<u64>();
        transfer.size.store(size, Ordering::Relaxed);
        if transfer.engine_size > 0 {
            let engine = &self.runtime.engine;
            let installed = self
                .installer
                .install(engine, &self.fetcher, &transfer.engine);
            if let Err(error) = installed.await {
                return Outcome::Failed(error.engine_detail(), error.to_string());
            }
        }
        let mut finished = 0;
        // Files already in place still go through `download`, which checks them.
        for (file, missing) in self.files.iter().zip(missing) {
            let progress = if missing {
                Arc::clone(&transfer.progress)
            } else {
                Arc::<Progress>::default()
            };
            progress.before.store(finished, Ordering::Relaxed);
            if let Err(error) = self.store.download(file, &self.fetcher, &progress).await {
                return failed(error);
            }
            if missing {
                finished += file.size;
                progress.downloaded.store(finished, Ordering::Relaxed);
            }
        }
        Outcome::Installed
    }
}

/// Why no model runs on this machine, if none does.
pub(crate) fn unsupported_platform() -> Option<String> {
    platform::reading_library().is_none().then(|| {
        format!(
            "Local speech models are not available on {}-{}.",
            platform::os(),
            platform::arch()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every model listed has its files, and their sizes add up to what
    /// upstream says an install takes.
    #[test]
    fn the_lists_agree() {
        let models = LocalModels::default();
        let listed = LISTING["models"].as_array().expect("models");
        assert_eq!(listed.len(), models.0.models.len());
        assert_eq!(listed.len(), 37);
        for model in listed {
            let id = model["id"].as_str().expect("an id");
            let files = models.files(id).expect(id);
            assert_eq!(model["files"].as_u64(), Some(total(&files)), "{id}");
        }
        let aligner = models.files(WORD_TIMING_MODEL_ID).expect("an aligner");
        assert_eq!(LISTING["wordTimingFiles"].as_u64(), Some(total(&aligner)));
    }
}
