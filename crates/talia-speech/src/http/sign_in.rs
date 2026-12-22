//! The routes of signing in to OpenRouter. Signing in saves a key, so it
//! needs what saving one does; the callback, where OpenRouter sends the
//! browser back, has no session and is let in by its `state`.

use std::sync::Arc;

use axum::http::{Method, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::MethodFilter;
use serde::Deserialize;
use serde_json::json;
use talia_app::Registry;
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::js;

use super::{Answered, Call, Refusal, Speech, no_content, ok, require, route};
use crate::cloud::sign_in::{self, Status};
use crate::cloud::{self, Provider};

const CALLBACK: &str = "/api/voice/cloud/openrouter/callback";
/// `signIn.raw.html`.
const PAGE: &str = include_str!("../sign_in.html");

/// `OpenRouter returns only to https, or to this machine over http.`
fn is_callback(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|address| {
        address.path() == CALLBACK
            && address.username().is_empty()
            && address.password().is_none_or(str::is_empty)
            && (address.scheme() == "https"
                || address.scheme() == "http" && address.host_str() == Some("localhost"))
    })
}

/// A state as the schema takes it.
fn is_state(state: &str) -> bool {
    (1..=128).contains(&js::utf16_len(state))
}

async fn start(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let mut request = call
        .json::<serde_json::Map<String, serde_json::Value>>()
        .await?;
    // `null` asks for a code to paste; the key may not be left out.
    let callback = request.remove("callbackUrl").ok_or(Refusal::Undecodable)?;
    let callback =
        serde_json::from_value::<Option<String>>(callback).map_err(|_| Refusal::Undecodable)?;
    if callback
        .as_deref()
        .is_some_and(|url| js::utf16_len(url) > 2048)
    {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::SettingsWrite)?;
    if callback.as_deref().is_some_and(|url| !is_callback(url)) {
        return Err(Refusal::Invalid("invalid_command"));
    }
    let described = match speech.environment.get() {
        Some(environment) => environment.descriptor().await.ok(),
        None => None,
    };
    let named = described.as_ref().and_then(|value| value["label"].as_str());
    let label = format!("T3 Code ({})", named.unwrap_or_default());
    let now = speech.env.get().clock.monotonic();
    let random = speech.random.as_ref();
    let (address, state) = speech
        .sign_ins
        .start(random, now, callback.as_deref(), &label);
    ok(&json!({ "authorizationUrl": address, "state": state }))
}

/// Exchanges the code of a started sign-in for a key and saves it
/// (`OpenRouterSignIn.finish`).
async fn finish(speech: &Speech, state: &str, code: &str) -> Result<(), Status> {
    let time = Arc::clone(&speech.env.get().clock);
    // A used or unknown state must not overwrite how the real sign-in ended.
    let Some(verifier) = speech.sign_ins.take(state, time.monotonic()) else {
        return Err("expired");
    };
    let signed_in = async {
        let verifier = verifier.ok_or("expired")?;
        let key = sign_in::exchange(&speech.net, time.as_ref(), code, &verifier).await?;
        let key = cloud::api_key(&key).ok_or("unavailable")?;
        let provider = Provider::Openrouter.as_str();
        let patch = json!({ "cloudSpeechCredentials": { provider: key } });
        speech.patch(patch).await.map_err(|_| "unavailable")
    };
    let ended = signed_in.await;
    let status = ended.err().unwrap_or("signed-in");
    speech.sign_ins.ended(state, status, time.monotonic());
    ended
}

#[derive(Deserialize)]
struct Code {
    state: String,
    code: String,
}

async fn code(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let request = call.json::<Code>().await?;
    let pasted = js::trim(&request.code);
    if !is_state(&request.state) || pasted.is_empty() || js::utf16_len(pasted) > 4096 {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::SettingsWrite)?;
    let finished = finish(&speech, &request.state, pasted).await;
    finished.map_err(Refusal::SignIn)?;
    no_content()
}

#[derive(Deserialize)]
struct Asked {
    state: String,
}

async fn status(speech: Arc<Speech>, call: Call) -> Answered {
    let session = speech.session(&call.parts).await?;
    let state = call.json::<Asked>().await?.state;
    if !is_state(&state) {
        return Err(Refusal::Undecodable);
    }
    require(&session, Scope::SettingsWrite)?;
    let now = speech.env.get().clock.monotonic();
    ok(&json!({ "status": speech.sign_ins.status(&state, now) }))
}

/// The page OpenRouter returns to. Its words are fixed: nothing that was sent
/// is written into it.
async fn callback(speech: Arc<Speech>, call: Call) -> Answered {
    // Read before anything is waited for: a call is not shared across that.
    let sent = {
        let given = |name| call.query(name).filter(|value| !value.is_empty());
        (given("state"), given("code"))
    };
    let finished = match sent {
        (Some(state), Some(code)) => Some(finish(&speech, &state, &code).await),
        _ => None,
    };
    let (title, detail) = match finished {
        Some(Ok(())) => (
            "Signed in to OpenRouter",
            "Return to T3 Code. You can close this tab.",
        ),
        failed => (
            "OpenRouter sign-in didn’t finish",
            match failed {
                Some(Err("expired")) => "This OpenRouter sign-in expired. Sign in again.",
                Some(Err("rejected")) => "OpenRouter didn’t accept this sign-in. Sign in again.",
                Some(Err(_)) => "Couldn’t reach OpenRouter. Try again.",
                _ => "OpenRouter didn’t send a sign-in. Return to T3 Code and sign in again.",
            },
        ),
    };
    let page = PAGE
        .replace("__title__", title)
        .replace("__detail__", detail);
    let status = if matches!(finished, Some(Ok(()))) {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
    ];
    Ok((status, headers, page).into_response())
}

pub(super) fn register(app: &mut Registry, speech: &Arc<Speech>) {
    let get = MethodFilter::GET;
    let post = MethodFilter::POST;
    app.http(Method::GET, CALLBACK, route(speech, get, callback));
    let mut write = |path: &str, handler| app.http(Method::POST, path, handler);
    write(
        "/api/voice/cloud/openrouter/sign-in",
        route(speech, post, start),
    );
    write(
        "/api/voice/cloud/openrouter/sign-in/code",
        route(speech, post, code),
    );
    write(
        "/api/voice/cloud/openrouter/sign-in/status",
        route(speech, post, status),
    );
}
