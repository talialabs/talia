//! The routes of speech through a provider with the user's key. Keys are
//! settings; they are secrets, and nothing here writes one anywhere but there.

use std::sync::Arc;

use axum::http::Method;
use axum::routing::MethodFilter;
use serde::Serialize;
use serde_json::{Value, json};
use talia_app::Registry;
use talia_contracts::{AuthEnvironmentScope as Scope, SecretReference, ServerSettings};

use super::{Answered, Call, Refusal, Speech, no_content, ok, require, route};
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
    if let Some(warm) = call.query("warm") {
        Provider::named(&warm).ok_or(Refusal::Undecodable)?;
    }
    require(&session, Scope::OrchestrationOperate)?;
    ok(&configured(&speech.settings.get().current()))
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
    speech
        .patcher
        .get()
        .patch(patch)
        .await
        .map_err(|error| Refusal::Internal(format!("{error:?}")))?;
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
    upload::decode(&body).ok_or_else(invalid)?;
    let settings = speech.settings.get().current();
    let refuse = |reason| Refusal::Cloud(provider.as_str(), reason);
    if cloud::credential(&settings, provider).is_none() {
        return Err(refuse("missing-key"));
    }
    if provider == Provider::Openrouter && model.is_none() {
        return Err(refuse("model-unavailable"));
    }
    Err(refuse("unavailable"))
}

pub(super) fn register(app: &mut Registry, speech: &Arc<Speech>) {
    let get = MethodFilter::GET;
    let post = MethodFilter::POST;
    app.http(
        Method::GET,
        "/api/voice/cloud/keys",
        route(speech, get, keys),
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
