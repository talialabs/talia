//! What the providers have: OpenRouter's public lists of models, and the voices
//! an account has for reading aloud.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use http_body_util::{BodyExt as _, Limited};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use talia_prims::{Clock, clock, js};
use tokio::sync::OnceCell;

use super::Provider;
use super::net::Net;

/// How long a public list is kept.
const KEEP: Duration = Duration::from_secs(600);
/// The longest a list is waited for.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Library voices list every verified language, so 100 can pass 1 MiB.
const VOICES_LIMIT: usize = 4 << 20;
const LIMIT: usize = 1 << 20;

/// A read of a list, which all who ask while it runs wait for.
type Reading<T> = Arc<OnceCell<Result<Arc<T>, &'static str>>>;

struct State<T> {
    kept: Option<(Duration, Arc<T>)>,
    reading: Option<Reading<T>>,
}

/// A list that is kept once it has been read. A failure is not kept
/// (`Effect.cachedWithTTL` with no time for it).
struct Kept<T>(Mutex<State<T>>);

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self(Mutex::new(State {
            kept: None,
            reading: None,
        }))
    }
}

impl<T> Kept<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The list, kept or read now by `read`.
    async fn get(
        &self,
        time: &dyn Clock,
        read: impl Future<Output = Result<T, &'static str>>,
    ) -> Result<Arc<T>, &'static str> {
        let reading = {
            let mut state = self.state();
            let now = time.monotonic();
            if let Some((at, value)) = &state.kept
                && now.saturating_sub(*at) < KEEP
            {
                return Ok(Arc::clone(value));
            }
            Arc::clone(state.reading.get_or_insert_default())
        };
        let read = reading.get_or_init(|| async { read.await.map(Arc::new) });
        let read = read.await.clone();
        let mut state = self.state();
        // The first to see the read end keeps what it gave.
        let current = state.reading.as_ref();
        if current.is_some_and(|current| Arc::ptr_eq(current, &reading)) {
            state.reading = None;
            if let Ok(value) = &read {
                state.kept = Some((time.monotonic(), Arc::clone(value)));
            }
        }
        read
    }
}

#[derive(Serialize)]
pub(crate) struct Named {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
pub(crate) struct Catalogs {
    dictation: Kept<Vec<Named>>,
    speech: Kept<Vec<Value>>,
}

/// Reads JSON from a list's address. The error is the status, if there was one.
async fn read<T: serde::de::DeserializeOwned>(
    net: &Net,
    url: &str,
    key: Option<(Provider, &str)>,
    limit: usize,
) -> Result<T, Option<u16>> {
    let response = net.send(url, key, None).await.map_err(|_| None)?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(Some(status));
    }
    let body = Limited::new(response.into_body(), limit);
    let body = body.collect().await.map_err(|_| None)?.to_bytes();
    serde_json::from_slice(&body).map_err(|_| None)
}

/// `synthesisErrorReason`.
pub(crate) fn synthesis_reason(status: Option<u16>) -> &'static str {
    match status {
        Some(401 | 403) => "rejected-key",
        Some(429) => "rate-limit",
        _ => "unavailable",
    }
}

#[derive(Deserialize)]
struct Data<T> {
    data: Vec<T>,
}

impl Catalogs {
    /// OpenRouter's models that write speech down with no data kept.
    pub(crate) async fn dictation(
        &self,
        net: &Net,
        time: &dyn Clock,
    ) -> Result<Arc<Vec<Named>>, &'static str> {
        #[derive(Deserialize)]
        struct Entry {
            id: String,
            name: Option<String>,
        }
        let read = async {
            let url =
                "https://openrouter.ai/api/v1/models?output_modalities=transcription&zdr=true";
            let fetch = read::<Data<Entry>>(net, url, None, VOICES_LIMIT);
            let listed = clock::timeout(time, TIMEOUT, fetch).await;
            let listed = listed.and_then(Result::ok).ok_or("unavailable")?;
            let models = listed
                .data
                .into_iter()
                .filter(|entry| super::is_model_id(&entry.id))
                .map(|entry| {
                    let name = entry.name.as_deref().map(js::trim).unwrap_or_default();
                    let name = if name.is_empty() { &entry.id } else { name };
                    Named {
                        name: name.to_owned(),
                        id: entry.id,
                    }
                });
            Ok(models.collect())
        };
        self.dictation.get(time, read).await
    }

    /// The models of a provider that reads aloud, each with its voices.
    pub(crate) async fn voices(
        &self,
        net: &Net,
        time: &dyn Clock,
        provider: Provider,
        key: Option<&str>,
    ) -> Result<Arc<Vec<Value>>, &'static str> {
        let key = key.map(|key| (provider, key));
        let read = async {
            let fetch = async {
                match provider {
                    Provider::Elevenlabs => elevenlabs(net, key).await,
                    Provider::Xai => xai(net, key).await,
                    Provider::Openrouter | Provider::Openai => openrouter(net).await,
                }
            };
            let models = clock::timeout(time, TIMEOUT, fetch).await;
            models.unwrap_or(Err("unavailable"))
        };
        // OpenRouter's list is public; the others are an account's own.
        if provider == Provider::Openrouter {
            self.speech.get(time, read).await
        } else {
            read.await.map(Arc::new)
        }
    }
}

async fn xai(net: &Net, key: Option<(Provider, &str)>) -> Result<Vec<Value>, &'static str> {
    #[derive(Deserialize)]
    struct Voice {
        voice_id: String,
    }
    #[derive(Deserialize)]
    struct Voices {
        voices: Vec<Voice>,
    }
    let url = "https://api.x.ai/v1/tts/voices";
    // Upstream does not tell a refused key from a failure here.
    let listed = read::<Voices>(net, url, key, LIMIT).await;
    let listed = listed.map_err(|_| "unavailable")?;
    let voices = listed.voices.into_iter().map(|voice| voice.voice_id);
    let voices = voices.collect::<Vec<_>>();
    Ok(vec![
        json!({ "id": "grok-tts", "name": "Grok TTS", "voices": voices }),
    ])
}

async fn elevenlabs(net: &Net, key: Option<(Provider, &str)>) -> Result<Vec<Value>, &'static str> {
    #[derive(Deserialize)]
    struct Model {
        model_id: String,
        name: Option<String>,
        can_do_text_to_speech: Option<bool>,
    }
    #[derive(Deserialize)]
    struct Voice {
        voice_id: String,
        name: String,
    }
    #[derive(Deserialize)]
    struct Voices {
        voices: Vec<Voice>,
    }
    let api = "https://api.elevenlabs.io";
    let url = format!("{api}/v1/models");
    let models = read::<Vec<Model>>(net, &url, key, VOICES_LIMIT).await;
    let models = models.map_err(synthesis_reason)?;
    let url = format!("{api}/v2/voices?page_size=100");
    let voices = read::<Voices>(net, &url, key, VOICES_LIMIT).await;
    let voices = voices.map_err(synthesis_reason)?.voices;
    let names = voices
        .iter()
        .map(|voice| (voice.voice_id.clone(), Value::from(voice.name.as_str())))
        .collect::<Map<_, _>>();
    let ids = voices.into_iter().map(|voice| voice.voice_id);
    let ids = ids.collect::<Vec<_>>();
    Ok(models
        .into_iter()
        .filter(|model| model.can_do_text_to_speech != Some(false))
        .map(|model| {
            let name = model.name.filter(|name| !name.is_empty());
            let name = name.unwrap_or_else(|| model.model_id.clone());
            json!({ "id": model.model_id, "name": name, "voices": ids, "voiceNames": names })
        })
        .collect())
}

async fn openrouter(net: &Net) -> Result<Vec<Value>, &'static str> {
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        name: Option<String>,
        supported_voices: Option<Vec<String>>,
    }
    let url = "https://openrouter.ai/api/v1/models?output_modalities=speech";
    let listed = read::<Data<Entry>>(net, url, None, LIMIT).await;
    let listed = listed.map_err(|_| "unavailable")?;
    Ok(listed
        .data
        .into_iter()
        .map(|entry| {
            let name = entry.name.filter(|name| !name.is_empty());
            let name = name.unwrap_or_else(|| entry.id.clone());
            let voices = entry.supported_voices.unwrap_or_default();
            json!({ "id": entry.id, "name": name, "voices": voices })
        })
        .collect())
}
