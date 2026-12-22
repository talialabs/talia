//! The routes of speech through a provider with the user's key. Keys are
//! settings; they are secrets, and nothing here writes one anywhere but there.

use std::sync::Arc;

use axum::http::Method;
use axum::routing::MethodFilter;
use serde::Serialize;
use serde_json::{Value, json};
use talia_app::Registry;
use talia_contracts::{AuthEnvironmentScope as Scope, SecretReference, ServerSettings};
use talia_prims::clock;

use super::{Answered, Call, Refusal, Speech, no_content, ok, require, route};
use crate::cloud::transcribe::{self, Ask};
use crate::cloud::{self, Provider};
use crate::upload;

/// The most a recording may be, as upstream takes it.
const UPLOAD_LIMIT: usize = 1 << 30;

#[derive(Serialize)]
struct Keys {
    openai: bool,
    xai: bool,
    openrouter: bool,
    elevenlabs: bool,
}

fn configured(settings: &ServerSettings) -> Keys {
    let has = |provider| cloud::credential(settings, provider).is_some();
    Keys {
        openai: has(Provider::Openai),
        xai: has(Provider::Xai),
        openrouter: has(Provider::Openrouter),
        elevenlabs: has(Provider::Elevenlabs),
    }
}

/// Which providers have a key.
async fn keys(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let warm = call
        .query("warm")
        .map(|warm| Provider::named(&warm).ok_or(Refusal::Undecodable))
        .transpose()?;
    require(&session, Scope::OrchestrationOperate)?;
    let keys = configured(&speech.settings.get().current());
    // The public catalog is read while the user records, so stopping does not
    // wait for it.
    if warm == Some(Provider::Openrouter) && keys.openrouter {
        let speech = Arc::clone(&speech);
        tokio::spawn(async move {
            let clock = Arc::clone(&speech.env.get().clock);
            let listed = speech.catalogs.dictation(&speech.net, clock.as_ref());
            if let Err(reason) = listed.await {
                tracing::debug!(reason, "the catalog was not read ahead");
            }
        });
    }
    ok(&keys)
}

/// Saves a key, or with `null` forgets it.
async fn set_key(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let provider = Provider::named(&call.provider).ok_or(Refusal::Undecodable)?;
    let mut request = call.json::<serde_json::Map<String, Value>>().await?;
    let (value, reference) = match request.remove("key").ok_or(Refusal::Undecodable)? {
        Value::Null => (Value::from(""), false),
        Value::String(key) => {
            let key = cloud::api_key(&key).ok_or(Refusal::Undecodable)?;
            (Value::from(key), false)
        }
        other => {
            let reference = serde_json::from_value::<SecretReference>(other);
            let reference = reference.map_err(|_| Refusal::Undecodable)?;
            let value = serde_json::to_value(reference).map_err(Refusal::internal)?;
            (value, true)
        }
    };
    require(&session, Scope::SettingsWrite)?;
    // Naming a secret of a vault needs what the same settings patch would.
    if reference {
        require(&session, Scope::ProvidersManage)?;
    }
    let patch = json!({ "cloudSpeechCredentials": { provider.as_str(): value } });
    speech.patch(patch).await?;
    no_content()
}

/// The model a request names, if it names one at all.
fn model(call: &Call) -> Result<Option<String>, Refusal> {
    match call.query("model") {
        Some(model) if !cloud::is_model_id(&model) => Err(Refusal::Undecodable),
        model => Ok(model),
    }
}

/// A recording for a provider to write down.
async fn transcribe(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let provider = Provider::named(&call.provider).ok_or(Refusal::Undecodable)?;
    let model = model(&call)?;
    require(&session, Scope::OrchestrationOperate)?;
    let invalid = || Refusal::Invalid("invalid_audio");
    let body = call.bytes(UPLOAD_LIMIT).await.ok_or_else(invalid)?;
    let upload = upload::decode(&body).ok_or_else(invalid)?;
    let env = speech.env.get();
    let written = async {
        let refuse = |reason| Refusal::Cloud(provider.as_str(), reason);
        let settings = speech.settings.get().current();
        let source = cloud::credential(&settings, provider).ok_or_else(|| refuse("missing-key"))?;
        let model = match model {
            None if provider == Provider::Openrouter => return Err(refuse("model-unavailable")),
            model => model.unwrap_or_default(),
        };
        let sound = transcribe::sound(&upload).ok_or_else(invalid)?;
        if provider == Provider::Openrouter {
            let catalog = speech.catalogs.dictation(&speech.net, env.clock.as_ref());
            let listed = catalog.await.map_err(refuse)?;
            if !listed.iter().any(|listed| listed.id == model) {
                return Err(refuse("model-unavailable"));
            }
        }
        let key = cloud::resolve_key(Some(source)).map_err(refuse)?;
        // The catalog may have outlived the key this started with.
        let current = speech.settings.get().current();
        match cloud::credential(&current, provider) {
            None => return Err(refuse("missing-key")),
            Some(current) if current != source => return Err(refuse("key-changed")),
            Some(_) => {}
        }
        let boundary = env.uuids.v4();
        let ask = Ask {
            provider,
            model: &model,
            options: &upload.options,
            sound,
            boundary: &boundary,
        };
        ask.send(&speech.net, &key).await.map_err(refuse)
    };
    let text = clock::timeout(env.clock.as_ref(), transcribe::TIMEOUT, written).await;
    let text = text.ok_or(Refusal::Cloud(provider.as_str(), "unavailable"))??;
    ok(&json!({ "text": text }))
}

/// OpenRouter's models that can write speech down.
async fn models(speech: Arc<Speech>, call: Call) -> Answered {
    speech.operator(&call.parts).await?;
    let env = speech.env.get();
    let listed = speech.catalogs.dictation(&speech.net, env.clock.as_ref());
    let models = listed
        .await
        .map_err(|reason| Refusal::Cloud("openrouter", reason))?;
    ok(&json!({ "models": *models }))
}

pub(super) fn register(app: &mut Registry, speech: &Arc<Speech>) {
    let get = MethodFilter::GET;
    let post = MethodFilter::POST;
    let mut read = |path: &str, handler| app.http(Method::GET, path, handler);
    read("/api/voice/cloud/keys", route(speech, get, keys));
    read(
        "/api/voice/cloud/openrouter/models",
        route(speech, get, models),
    );
    let mut write = |path: &str, handler| app.http(Method::POST, path, handler);
    write(
        "/api/voice/cloud/{provider}/key",
        route(speech, post, set_key),
    );
    write(
        "/api/voice/cloud/{provider}/transcribe",
        route(speech, post, transcribe),
    );
}
